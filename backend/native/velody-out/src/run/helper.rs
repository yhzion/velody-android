use std::collections::VecDeque;
use std::io;
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

use super::spec::{Actor, CommandSpec, OutError};
use super::stream::{Line, Lines};
use super::sys::{self, Launch, Process};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReplyFraming {
    ArrayId,
    ObjectUntil,
    KeyMatch,
    EmptyLine,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OnTimeout {
    Kill,
    Keep,
}

pub struct HelperSpec {
    pub command: CommandSpec,
    pub inherit_stderr: bool,
    pub framing: ReplyFraming,
    pub on_timeout: OnTimeout,
    pub max_line_bytes: usize,
}

impl HelperSpec {
    pub const DEFAULT_MAX_LINE_BYTES: usize = 1 << 25;
}

pub struct HelperAsk {
    pub payload: Value,
    pub timeout: Duration,
    pub until_key: Option<String>,
    pub answer_key: Option<String>,
    pub item_key: Option<String>,
    pub done_key: Option<String>,
}

pub struct JsonHelper {
    spec: HelperSpec,
    actor: Actor,
    active: Option<Resident>,
    next_id: u64,
}

struct Session {
    _stop: oneshot::Sender<()>,
    read: Lines<ChildStdout>,
    write: ChildStdin,
    outgoing: VecDeque<Frame>,
    // Untagged replies cannot be reassigned to a subsequent request on timeout.
    abandoned: VecDeque<Match>,
}

struct Resident {
    pid: Option<u32>,
    session: Option<Session>,
    wait: JoinHandle<Result<(), OutError>>,
}

impl Resident {
    fn new(mut process: Process, read: Lines<ChildStdout>, write: ChildStdin) -> Self {
        let pid = process.pid();
        let (stop, closed) = oneshot::channel();
        let wait = velody_logic::sys::task(async move {
            let result = tokio::select! {
                result = process.wait() => result,
                _ = closed => process.kill_and_wait().await,
            };
            if let Err(error) = &result {
                tracing::warn!("{} ({}): {error}", process.actor.shape, process.actor.program);
            }
            result.map(|_| ())
        });
        let session = Session { _stop: stop, read, write, outgoing: VecDeque::new(), abandoned: VecDeque::new() };
        Self { pid, session: Some(session), wait }
    }

    async fn close(self) -> Result<(), OutError> {
        drop(self.session);
        self.wait.await.map_err(|e| OutError::Spawn(io::Error::other(e)))?
    }
}

struct Frame {
    id: u64,
    data: Vec<u8>,
    sent: usize,
}

struct Pending<'a> {
    id: u64,
    deadline: Instant,
    filter: &'a HelperAsk,
    matcher: Match,
    result: Option<Result<Value, OutError>>,
}

#[derive(Default)]
struct Match {
    until: Option<String>,
    answer: Option<String>,
    item: Option<String>,
    done: Option<String>,
    parts: Vec<Value>,
}

impl JsonHelper {
    pub fn new(spec: HelperSpec) -> Self {
        let actor = Actor::new("run.helper", &spec.command);
        Self { spec, actor, active: None, next_id: 0 }
    }

    pub fn pid(&self) -> Option<u32> {
        self.active.as_ref().filter(|child| child.session.is_some()).and_then(|child| child.pid)
    }

    pub fn alive(&self) -> bool {
        self.active.as_ref().is_some_and(|child| child.session.is_some() && !child.wait.is_finished())
    }

    pub fn warm(&mut self) -> Result<Option<u32>, OutError> {
        if !self.alive() {
            let mut launch = Launch::new(&self.spec.command);
            launch.pdeathsig = true;
            launch.stdin = Stdio::piped();
            launch.stdout = Stdio::piped();
            if self.spec.inherit_stderr {
                launch.stderr = Stdio::inherit();
            }
            let mut process = sys::spawn(launch, self.actor).map_err(|e| self.actor.error(e))?;
            let missing = || self.actor.error(OutError::Spawn(io::Error::other("missing helper pipe")));
            let read = Lines::new(process.child.stdout.take().ok_or_else(missing)?, self.spec.max_line_bytes);
            let write = process.child.stdin.take().ok_or_else(missing)?;
            self.active = Some(Resident::new(process, read, write));
        }
        Ok(self.pid())
    }

    pub async fn close(&mut self) -> Result<(), OutError> {
        if let Some(child) = self.active.take() {
            child.close().await.map_err(|e| self.actor.error(e))?;
        }
        Ok(())
    }

    pub async fn ask(&mut self, ask: &HelperAsk) -> Result<Value, OutError> {
        self.batch(std::slice::from_ref(ask)).await?.into_iter().next().unwrap_or_else(|| Err(self.actor.error(OutError::HelperEnded)))
    }

    /// ID framings pipeline all calls. Untagged framings serialize them, since
    /// a response has no ID by which to recover its originating request.
    pub async fn ask_parallel(&mut self, asks: &[HelperAsk]) -> Result<Vec<Result<Value, OutError>>, OutError> {
        if self.spec.framing.tagged() {
            return self.batch(asks).await;
        }
        let mut answers = Vec::with_capacity(asks.len());
        for ask in asks {
            answers.push(self.ask(ask).await);
        }
        Ok(answers)
    }

    async fn batch(&mut self, asks: &[HelperAsk]) -> Result<Vec<Result<Value, OutError>>, OutError> {
        if asks.is_empty() {
            return Ok(Vec::new());
        }
        let framing = self.spec.framing;
        let mut jobs = Vec::with_capacity(asks.len());
        let mut frames = VecDeque::new();
        for ask in asks {
            let id = self.next_id;
            self.next_id = id.checked_add(1).ok_or_else(|| self.actor.error(protocol_error()))?;
            match framing.request(id, &ask.payload) {
                Ok(data) => {
                    frames.push_back(Frame { id, data, sent: 0 });
                    let deadline = Instant::now().checked_add(ask.timeout).ok_or_else(|| self.actor.error(OutError::InvalidArg))?;
                    jobs.push(Pending { id, deadline, filter: ask, matcher: Match::new(ask), result: None });
                }
                Err(e) => jobs.push(Pending { id, deadline: Instant::now(), filter: ask, matcher: Match::default(), result: Some(Err(e)) }),
            }
        }
        if !frames.is_empty() {
            self.warm()?;
            // A cancelled exchange drops its pipes and stop sender. Keep the reaper here so close can still join it.
            let child = self.active.as_mut().ok_or_else(|| self.actor.error(OutError::HelperEnded))?;
            let mut session = child.session.take().ok_or_else(|| self.actor.error(OutError::HelperEnded))?;
            session.outgoing.append(&mut frames);
            match session.exchange(framing, self.spec.on_timeout, &mut jobs).await {
                Ok(true) => child.session = Some(session),
                Ok(false) => {
                    drop(session);
                    self.close().await?;
                }
                Err(error) => {
                    drop(session);
                    if let Err(cleanup) = self.close().await {
                        self.actor.log(cleanup);
                    }
                    return Err(self.actor.error(error));
                }
            }
        }
        Ok(jobs.into_iter().map(|job| job.result.unwrap_or(Err(OutError::HelperEnded)).map_err(|e| self.actor.error(e))).collect())
    }
}

impl Session {
    async fn exchange(&mut self, framing: ReplyFraming, on_timeout: OnTimeout, jobs: &mut [Pending<'_>]) -> Result<bool, OutError> {
        while let Some(deadline) = jobs.iter().filter(|job| job.result.is_none()).map(|job| job.deadline).min() {
            tokio::select! {
                biased;
                () = sleep_until(deadline) => {
                    let now = Instant::now();
                    for job in jobs.iter_mut().filter(|job| job.result.is_none() && job.deadline <= now) {
                        job.result = Some(Err(OutError::timeout()));
                        let unsent = self.outgoing.iter().any(|f| f.id == job.id && f.sent == 0);
                        self.outgoing.retain(|f| f.id != job.id || f.sent != 0);
                        if !framing.tagged() && !unsent { self.abandoned.push_back(Match::new(job.filter)); }
                    }
                    if on_timeout == OnTimeout::Kill { return Ok(false); }
                }
                row = self.read.next() => match row? {
                    Line::Eof => return Ok(false),
                    Line::TooLong => {
                        for job in jobs.iter_mut().filter(|job| job.result.is_none()) {
                            job.result = Some(Err(protocol_error()));
                            self.outgoing.retain(|f| f.id != job.id || f.sent != 0);
                        }
                        self.abandoned.pop_front();
                    }
                    Line::Data(line) => self.dispatch(framing, &line, jobs)?,
                },
                sent = send_next(&mut self.write, self.outgoing.front_mut()), if !self.outgoing.is_empty() => match sent {
                    Ok(true) => { self.outgoing.pop_front(); }
                    Ok(false) => (),
                    Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(false),
                    Err(e) => return Err(OutError::Spawn(e)),
                }
            }
            tokio::task::consume_budget().await;
        }
        Ok(true)
    }

    fn dispatch(&mut self, framing: ReplyFraming, line: &[u8], jobs: &mut [Pending<'_>]) -> Result<(), OutError> {
        let row = if framing == ReplyFraming::EmptyLine {
            Value::Bool(line == b"\n")
        } else {
            serde_json::from_slice(line).map_err(|_no_json| protocol_error())?
        };
        if !framing.tagged()
            && let Some(old) = self.abandoned.front_mut()
        {
            if old.receive(framing, row, false).is_some() {
                self.abandoned.pop_front();
            }
            return Ok(());
        }
        // What answers nothing carries no number, as the line with which a listener says that it is ready: Python looks each
        // line up by its number and lets the others go.
        if framing == ReplyFraming::ObjectUntil && row.get("id").is_none() {
            return Ok(());
        }
        let id = framing.id(&row)?;
        if let Some(job) = jobs.iter_mut().find(|job| job.result.is_none() && id.is_none_or(|i| i == job.id)) {
            job.result = job.matcher.receive(framing, row, true);
        }
        Ok(())
    }
}

async fn send_next(pipe: &mut ChildStdin, frame: Option<&mut Frame>) -> io::Result<bool> {
    let Some(frame) = frame else {
        return Ok(true);
    };
    let tail = frame.data.get(frame.sent..).ok_or_else(|| io::Error::other("invalid write position"))?;
    let count = pipe.write(tail).await?;
    if count == 0 {
        return Err(io::ErrorKind::WriteZero.into());
    }
    frame.sent = frame.sent.saturating_add(count);
    Ok(frame.sent == frame.data.len())
}

mod framing;
use framing::protocol_error;
