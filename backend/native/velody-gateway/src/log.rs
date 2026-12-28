//! The log as Python's `basicConfig` writes it, `time name LEVEL message` on stderr: a `tracing` subscriber that
//! takes the name of the Python logger from the target of an event.

use std::fmt;
use std::panic::Location;

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Metadata, Subscriber, span};
use velody_logic::py::date::strftime_system;
use velody_logic::sys;

/// `logging.getLogger("velody.gateway")`
pub const GATEWAY: &str = "velody.gateway";
/// The logger of the server library, which says what becomes of an opening.
pub const SERVER: &str = "websockets.server";

struct Journal {
    most: Level,
}

#[derive(Default)]
struct Message(String);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

/// `%(asctime)s`: the local time, to the millisecond.
fn stamp() -> String {
    let now = sys::wall_secs();
    let day = strftime_system("%Y-%m-%d %H:%M:%S", now).unwrap_or_default();
    format!("{day},{:03}", (now.fract() * 1000.0).floor())
}

impl Subscriber for Journal {
    fn enabled(&self, about: &Metadata<'_>) -> bool {
        *about.level() <= self.most
    }

    fn new_span(&self, _attributes: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }

    fn record(&self, _span: &span::Id, _values: &span::Record<'_>) {}

    fn record_follows_from(&self, _span: &span::Id, _follows: &span::Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut message = Message::default();
        event.record(&mut message);
        let about = event.metadata();
        let level = match *about.level() {
            Level::ERROR => "ERROR",
            Level::WARN => "WARNING",
            Level::INFO => "INFO",
            Level::DEBUG | Level::TRACE => "DEBUG",
        };
        // An error says where it was written, on a line of its own, as a traceback does in Python: the night's look at her own
        // mistakes counts by it (`velody_logic::growth::errors`). What this file says itself names no place of a fault.
        match about.file().filter(|file| *about.level() == Level::ERROR && *file != file!()) {
            Some(file) => sys::report(format_args!("{} {} {level} {}\n  at {file}", stamp(), about.target(), message.0)),
            None => sys::report(format_args!("{} {} {level} {}", stamp(), about.target(), message.0)),
        }
    }

    fn enter(&self, _span: &span::Id) {}

    fn exit(&self, _span: &span::Id) {}
}

/// From here on events are written; `debug` as `VELODY_DEBUG_LOG=1`.
///
/// # Errors
///
/// When something else writes them already.
pub fn init(debug: bool) -> Result<(), tracing::subscriber::SetGlobalDefaultError> {
    tracing::subscriber::set_global_default(Journal { most: if debug { Level::DEBUG } else { Level::INFO } })
}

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
    tracing::error!(target: GATEWAY, "{said}");
}
