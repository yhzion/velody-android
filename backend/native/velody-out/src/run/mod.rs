//! Linux subprocess shapes with explicit I/O, deadlines and ownership.
//!
//! Async operations and helper startup run on a Tokio runtime with I/O and
//! time enabled. The Linux launcher requires `close_range(CLOEXEC)` so an
//! inherited descriptor cannot silently leak to an exec'd program.

mod collect;
mod detached;
mod group;
mod helper;
mod pipe;
mod piped;
mod resolve;
mod sandbox;
mod shared;
mod spec;
mod stream;
mod sys;
mod text;

pub use collect::collect;
pub use detached::{DetachedChild, DetachedOut, DetachedSpec, Shutdown, spawn_detached};
pub use group::{GroupSpec, run_group};
pub use helper::{HelperAsk, HelperSpec, JsonHelper, OnTimeout, ReplyFraming};
pub use pipe::{PipeOut, PipeSpec, run_pipe};
pub use piped::{Piped, PipedChild, Row, Rows, piped};
pub use resolve::{ResolveSpec, resolve};
pub use sandbox::{SandboxSpec, run_sandbox};
pub use shared::{SharedHelper, Unanswered};
pub use spec::{
    CollectSpec, Collected, CommandSpec, Decode, EnvSpec, Exit, OutError, OutputData, StderrSpec, StdinSpec, StdoutSpec, StopPolicy,
};
pub use stream::{Following, Pieces, StreamMode, StreamOut, StreamSpec, follow, pieces, run_stream};
pub use text::{NotRun, Ran, TextRun, text};

#[cfg(test)]
mod tests;
