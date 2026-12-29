//! A program that runs for as long as it is wanted and is fed while it runs: the listener that answers line by line
//! (`songs.Resident`), and the one that writes down a song as it is sung (`songs.record`). Dropping it kills it, and it dies
//! with this process.

use std::io;
use std::process::Stdio;

use tokio::process::{ChildStdin, ChildStdout};

use super::spec::{Actor, CommandSpec, Exit, OutError};
use super::stream::{Line, Lines};
use super::sys::{self, Launch, Process};

/// A line of its answers may be so long, as the Python's reader takes them.
const MAX_ROW: usize = 1 << 25;

pub struct Piped {
    pub child: PipedChild,
    pub stdin: ChildStdin,
    /// What it says; `None` where its output goes where this process's does.
    pub rows: Option<Rows>,
}

pub struct PipedChild(Process);

impl PipedChild {
    /// Python's `returncode is not None`.
    pub fn has_exited(&mut self) -> bool {
        self.0.child.try_wait().map_or(true, |status| status.is_some())
    }

    pub async fn wait(&mut self) -> Result<Exit, OutError> {
        self.0.wait().await
    }

    /// Release the helper's resources before a different worker takes its place.
    pub async fn stop(mut self) -> Result<Exit, OutError> {
        self.0.kill_and_wait().await
    }
}

pub struct Rows(Lines<ChildStdout>);

pub enum Row {
    Line(Vec<u8>),
    /// Longer than any answer is: Python's reader gives up there.
    TooLong,
    End,
}

impl Rows {
    /// Cancel-safe.
    pub async fn next(&mut self) -> Result<Row, OutError> {
        Ok(match self.0.next().await? {
            Line::Data(row) => Row::Line(row),
            Line::TooLong => Row::TooLong,
            Line::Eof => Row::End,
        })
    }
}

/// Starts it with its input held; `read`: its output too. What it says on stderr goes where this process's does.
pub fn piped(command: &CommandSpec, read: bool) -> Result<Piped, OutError> {
    let actor = Actor::new("run.piped", command);
    let mut launch = Launch::new(command);
    launch.pdeathsig = true;
    launch.stdin = Stdio::piped();
    launch.stdout = if read { Stdio::piped() } else { Stdio::inherit() };
    launch.stderr = Stdio::inherit();
    let mut process = sys::spawn(launch, actor).map_err(|e| actor.error(e))?;
    let missing = || actor.error(OutError::Spawn(io::Error::other("missing pipe")));
    let stdin = process.child.stdin.take().ok_or_else(missing)?;
    let rows = if read { Some(Rows(Lines::new(process.child.stdout.take().ok_or_else(missing)?, MAX_ROW))) } else { None };
    Ok(Piped { child: PipedChild(process), stdin, rows })
}
