//! A helper that answers its requests in any order and is asked by many at once (`music.Helper`): a request is a line
//! `[number, ...]`, its answer a line `[number, good, result]`. `JsonHelper` has one asker at a time, so there a download of
//! minutes would hold back every search behind it.

use std::io;
use std::process::Stdio;
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until};
use velody_logic::py::{num, value};

use super::spec::{Actor, CommandSpec, OutError};
use super::stream::{Line, Lines};
use super::sys::{self, Launch, Process};

const MAX_LINE: usize = 1 << 25;
/// Requests that wait to be written; whoever asks beyond them waits, as at a full pipe.
const AT_THE_DOOR: usize = 64;

/// Why a request got no answer.
#[derive(Debug)]
pub enum Unanswered {
    /// The helper could not be started.
    NotStarted(OutError),
    /// The helper was gone before it got the request.
    Gone,
    /// It did not answer in time, and was killed for it.
    Silent,
    /// It ended, or was killed, with the request unanswered.
    Ended,
}

type Answer = Result<(bool, Value), Unanswered>;

struct Ask {
    number: u64,
    line: String,
    until: Instant,
    tell: oneshot::Sender<Answer>,
}

/// The process is started by the first request, and anew by the first one after it has ended. Dropping this kills it.
pub struct SharedHelper {
    command: CommandSpec,
    live: Mutex<Option<mpsc::Sender<Ask>>>,
    asked: AtomicU64,
}

impl SharedHelper {
    pub fn new(command: CommandSpec) -> Self {
        Self { command, live: Mutex::default(), asked: AtomicU64::new(0) }
    }

    /// Starts it before it is needed. Asks nobody anything.
    pub fn warm(&self) -> Result<(), OutError> {
        self.door().map(drop)
    }

    fn door(&self) -> Result<mpsc::Sender<Ask>, OutError> {
        let mut live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(door) = live.as_ref().filter(|door| !door.is_closed()) {
            return Ok(door.clone());
        }
        let actor = Actor::new("run.shared_helper", &self.command);
        let mut launch = Launch::new(&self.command);
        launch.pdeathsig = true;
        launch.stdin = Stdio::piped();
        launch.stdout = Stdio::piped();
        let mut process = sys::spawn(launch, actor).map_err(|e| actor.error(e))?;
        let missing = || actor.error(OutError::Spawn(io::Error::other("missing helper pipe")));
        let read = Lines::new(process.child.stdout.take().ok_or_else(missing)?, MAX_LINE);
        let write = process.child.stdin.take().ok_or_else(missing)?;
        let (door, asks) = mpsc::channel(AT_THE_DOOR);
        // The task ends with the process, or when the last sender of the door is dropped, and then kills it.
        drop(velody_logic::sys::task(serve(process, read, write, asks)));
        *live = Some(door.clone());
        drop(live);
        Ok(door)
    }

    /// Sends `[number, fields...]` and waits for `patience`. `Ok((false, why))`: the helper says that it failed.
    pub async fn ask(&self, fields: &[Value], patience: Duration) -> Answer {
        let door = self.door().map_err(Unanswered::NotStarted)?;
        let number = self.asked.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        let request = Value::Array(std::iter::once(Value::from(number)).chain(fields.iter().cloned()).collect());
        let mut line = num::json_dumps(&request, true, false, false);
        line.push('\n');
        let until = Instant::now().checked_add(patience).ok_or(Unanswered::Silent)?;
        let (tell, told) = oneshot::channel();
        door.send(Ask { number, line, until, tell }).await.map_err(|_closed| Unanswered::Gone)?;
        told.await.unwrap_or(Err(Unanswered::Ended))
    }
}

/// What one line of the helper is, as the Python's reader takes it.
enum Heard {
    Answer(u64, bool, Value),
    /// The reader of the Python fell over it and read no more: who waits, waits in vain.
    Deaf,
    /// The reader of the Python gave the helper up.
    Broken,
}

fn heard(line: &[u8]) -> Heard {
    let Ok(row) = serde_json::from_slice::<Value>(line) else {
        return Heard::Broken;
    };
    // `number, good, result = row`
    let unpacked = match &row {
        Value::Array(items) => items.len() == 3,
        Value::String(text) => text.chars().count() == 3,
        Value::Object(map) => map.len() == 3,
        Value::Null | Value::Bool(_) | Value::Number(_) => return Heard::Deaf,
    };
    if !unpacked {
        return Heard::Broken;
    }
    let Value::Array(mut items) = row else {
        return Heard::Deaf;
    };
    let (Some(result), Some(good), Some(number)) = (items.pop(), items.pop(), items.pop().and_then(|number| number.as_u64())) else {
        return Heard::Deaf;
    };
    Heard::Answer(number, value::truthy(&good), result)
}

async fn serve(mut process: Process, mut read: Lines<ChildStdout>, mut write: ChildStdin, mut asks: mpsc::Receiver<Ask>) {
    let mut waiting: Vec<(u64, Instant, oneshot::Sender<Answer>)> = Vec::new();
    let (mut out, mut sent) = (Vec::new(), 0_usize);
    let mut listening = true;
    loop {
        let due = waiting.iter().map(|(_, until, _)| *until).min();
        tokio::select! {
            biased;
            row = read.next(), if listening => match row {
                Ok(Line::Data(line)) => match heard(&line) {
                    Heard::Answer(number, good, result) => match waiting.iter().position(|(known, ..)| *known == number) {
                        // an asker who has left is not told
                        Some(at) => drop(waiting.swap_remove(at).2.send(Ok((good, result)))),
                        None => listening = false,
                    },
                    Heard::Deaf => listening = false,
                    Heard::Broken => break,
                },
                Ok(Line::Eof | Line::TooLong) | Err(_) => break,
            },
            () = sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                // one that hangs would keep the next ones waiting, too
                asks.close();
                let now = Instant::now();
                while let Some(at) = waiting.iter().position(|(_, until, _)| *until <= now) {
                    drop(waiting.swap_remove(at).2.send(Err(Unanswered::Silent)));
                }
                break;
            }
            ask = asks.recv() => {
                let Some(ask) = ask else { break };
                out.extend_from_slice(ask.line.as_bytes());
                waiting.push((ask.number, ask.until, ask.tell));
            }
            written = write.write(out.get(sent..).unwrap_or_default()), if sent < out.len() => {
                match written {
                    Ok(count) if count > 0 => sent = sent.saturating_add(count),
                    _ => break,
                }
                if sent >= out.len() {
                    out.clear();
                    sent = 0;
                }
            }
        }
        tokio::task::consume_budget().await;
    }
    asks.close(); // from here on nobody asks this one any more
    if let Err(error) = process.kill_and_wait().await {
        process.actor.log(error);
    }
    for (.., tell) in waiting {
        drop(tell.send(Err(Unanswered::Ended)));
    }
}
