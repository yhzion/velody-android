use std::io;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::ChildStdout;
use tokio::task::JoinHandle;

use super::collect::{bounded, write_input};
use super::group::stop_group;
use super::spec::{Actor, CommandSpec, Exit, OutError, StopPolicy};
use super::sys::{self, Launch, Process};

pub enum StreamMode {
    FeedStdin { chunks: Vec<Vec<u8>>, cancel_after_chunks: Option<usize> },
    ReadUntil { stdin: Vec<u8>, timeout: Duration, stop_when: Map<String, Value>, stop: StopPolicy },
}

pub struct StreamSpec {
    pub command: CommandSpec,
    pub mode: StreamMode,
}

pub struct StreamOut {
    pub lines: Vec<Value>,
    pub stopped_early: bool,
    pub exit: Exit,
}

pub async fn run_stream(spec: &StreamSpec) -> Result<StreamOut, OutError> {
    let actor = Actor::new("run.stream", &spec.command);
    match &spec.mode {
        StreamMode::FeedStdin { chunks, cancel_after_chunks } => feed(spec, chunks, *cancel_after_chunks, actor).await,
        StreamMode::ReadUntil { stdin, timeout, stop_when, stop } => read(spec, stdin, *timeout, stop_when, *stop, actor).await,
    }
    .map_err(|e| actor.error(e))
}

async fn feed(spec: &StreamSpec, chunks: &[Vec<u8>], cancel: Option<usize>, actor: Actor) -> Result<StreamOut, OutError> {
    let mut launch = Launch::new(&spec.command);
    launch.stdin = Stdio::piped();
    let mut p = sys::spawn(launch, actor)?;
    let mut pipe = p.child.stdin.take().ok_or_else(|| OutError::Spawn(io::Error::other("no stdin pipe")))?;
    let count = cancel.map_or(chunks.len(), |c| c.min(chunks.len()));
    for chunk in chunks.iter().take(count) {
        let result = async {
            pipe.write_all(chunk).await?;
            pipe.flush().await
        }
        .await;
        if let Err(error) = result {
            if let Err(cleanup) = p.kill_and_wait().await {
                actor.log(cleanup);
            }
            return Err(OutError::Spawn(error));
        }
    }
    drop(pipe);
    let stopped_early = cancel.is_some_and(|c| c <= chunks.len());
    let exit = if stopped_early { p.kill_and_wait().await? } else { p.wait().await? };
    Ok(StreamOut { lines: Vec::new(), stopped_early, exit })
}

async fn read(
    spec: &StreamSpec,
    bytes: &[u8],
    wall: Duration,
    stop_when: &Map<String, Value>,
    stop: StopPolicy,
    actor: Actor,
) -> Result<StreamOut, OutError> {
    let mut launch = Launch::new(&spec.command);
    launch.session = true;
    launch.stdin = Stdio::piped();
    launch.stdout = Stdio::piped();
    let mut p = sys::spawn(launch, actor)?;
    let stdin = p.child.stdin.take();
    let stdout = p.child.stdout.take().ok_or_else(|| OutError::Spawn(io::Error::other("no stdout pipe")))?;
    let mut reader = Lines::new(stdout, usize::MAX);
    let mut lines = Vec::new();
    let result = bounded(Some(wall), async {
        let mut give = std::pin::pin!(write_input(stdin, bytes));
        let mut gave = false;
        loop {
            tokio::select! {
                row = reader.next() => match row? {
                    Line::Data(line) => {
                        // Non-JSON output is not a protocol event (company_read._follow).
                        if let Ok(event) = serde_json::from_slice::<Value>(&line) {
                            let done = event.as_object().is_some_and(|o| stop_when.iter().all(|(k, v)| o.get(k) == Some(v)));
                            lines.push(event);
                            if done { return Ok(true); }
                        }
                    }
                    Line::Eof => return Ok(false),
                    Line::TooLong => return Err(OutError::Decode),
                },
                sent = &mut give, if !gave => { sent?; gave = true; }
            }
            tokio::task::consume_budget().await;
        }
    })
    .await;
    let exit = stop_group(&mut p, stop).await;
    match result {
        Some(Ok(stopped_early)) => Ok(StreamOut { lines, stopped_early, exit: exit? }),
        Some(Err(error)) => {
            if let Err(cleanup) = exit {
                actor.log(cleanup);
            }
            Err(error)
        }
        None => {
            exit?;
            Err(OutError::timeout())
        }
    }
}

/// A program in a group of its own that is given its input at once and then read line by line, for as long as the reader
/// wants (`company_read._once`). Dropping it kills the group; [`Following::end`] asks it to end first.
pub struct Following {
    process: Process,
    lines: Lines<ChildStdout>,
    /// Writes its input and closes it, beside whoever reads.
    input: JoinHandle<()>,
}

/// Starts `command` with `input` on its standard input; what it writes to standard error is thrown away. On a Tokio runtime.
pub fn follow(command: &CommandSpec, input: Vec<u8>) -> Result<Following, OutError> {
    let actor = Actor::new("run.follow", command);
    let mut launch = Launch::new(command);
    launch.session = true;
    launch.stdin = Stdio::piped();
    launch.stdout = Stdio::piped();
    let mut process = sys::spawn(launch, actor).map_err(|e| actor.error(e))?;
    let stdin = process.child.stdin.take();
    let stdout = process.child.stdout.take().ok_or_else(|| actor.error(OutError::Spawn(io::Error::other("no stdout pipe"))))?;
    let input = velody_logic::sys::task(async move {
        // it may have ended before it has read everything
        if let Err(error) = write_input(stdin, &input).await {
            actor.log(error);
        }
    });
    Ok(Following { process, lines: Lines::new(stdout, usize::MAX), input })
}

impl Following {
    /// The next line with what ends it; `None` when nothing more comes. Cancellation-safe.
    pub async fn line(&mut self) -> Result<Option<Vec<u8>>, OutError> {
        Ok(match self.lines.next().await? {
            Line::Data(line) => Some(line),
            Line::Eof => None,
            Line::TooLong => return Err(OutError::Decode),
        })
    }

    /// Ends the whole group as `stop` says, also what of it goes on when the program itself has ended.
    pub async fn end(mut self, stop: StopPolicy) -> Result<Exit, OutError> {
        let ended = stop_group(&mut self.process, stop).await;
        self.input.abort();
        ended
    }
}

/// A program whose output is taken in pieces of one size, as the pictures of a video are. Dropping it kills it, and it dies with this
/// process.
pub struct Pieces {
    out: ChildStdout,
    _process: Process,
}

/// Starts `command` without input; what it writes to standard error goes where this process's does. On a Tokio runtime.
pub fn pieces(command: &CommandSpec) -> Result<Pieces, OutError> {
    let actor = Actor::new("run.pieces", command);
    let mut launch = Launch::new(command);
    launch.pdeathsig = true;
    launch.stdout = Stdio::piped();
    launch.stderr = Stdio::inherit();
    let mut process = sys::spawn(launch, actor).map_err(|e| actor.error(e))?;
    let out = process.child.stdout.take().ok_or_else(|| actor.error(OutError::Spawn(io::Error::other("no stdout pipe"))))?;
    Ok(Pieces { out, _process: process })
}

impl Pieces {
    /// Fills `piece`; false when no whole one comes any more.
    pub async fn fill(&mut self, piece: &mut [u8]) -> io::Result<bool> {
        match self.out.read_exact(piece).await {
            Ok(_) => Ok(true),
            Err(why) if why.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
            Err(why) => Err(why),
        }
    }
}

pub(crate) enum Line {
    Data(Vec<u8>),
    TooLong,
    Eof,
}

/// Cancellation-safe line reader. It discards an over-limit line through its
/// delimiter without retaining the overflow, then resumes at a fresh line.
pub(crate) struct Lines<R> {
    reader: BufReader<R>,
    max: usize,
    partial: Vec<u8>,
    overflow: bool,
}

impl<R: AsyncRead + Unpin> Lines<R> {
    pub(crate) fn new(reader: R, max: usize) -> Self {
        Self { reader: BufReader::new(reader), max, partial: Vec::new(), overflow: false }
    }

    pub(crate) async fn next(&mut self) -> Result<Line, OutError> {
        loop {
            let buf = self.reader.fill_buf().await.map_err(OutError::Spawn)?;
            let end = buf.iter().position(|b| *b == b'\n');
            let count = end.map_or(buf.len(), |pos| pos.saturating_add(1));
            if !self.overflow {
                self.overflow = count > self.max.saturating_sub(self.partial.len());
                if !self.overflow {
                    self.partial.extend(buf.iter().take(count));
                }
            }
            self.reader.consume(count);
            if end.is_some() || count == 0 {
                return Ok(if std::mem::take(&mut self.overflow) {
                    self.partial.clear();
                    Line::TooLong
                } else if count == 0 && self.partial.is_empty() {
                    Line::Eof
                } else {
                    Line::Data(std::mem::take(&mut self.partial))
                });
            }
            tokio::task::consume_budget().await;
        }
    }
}
