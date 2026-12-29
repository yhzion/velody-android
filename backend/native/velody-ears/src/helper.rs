//! What the resident helpers share (`backend/stage/helper.py`): how they take their requests, and how they run a program
//! meanwhile.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::os::fd::BorrowedFd;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{Errno, read};
use velody_out::run::{CollectSpec, CommandSpec, OutError, OutputData, collect};

/// The longest a program may take.
const PATIENCE: Duration = Duration::from_secs(300);

/// The rows on stdin, one by one, until nobody has asked for `idle`. Nothing else may read stdin meanwhile.
#[must_use]
pub fn requests(idle: Duration) -> Requests<'static> {
    Requests::new(rustix::stdio::stdin(), idle)
}

/// See [`requests`].
pub struct Requests<'fd> {
    source: BorrowedFd<'fd>,
    idle: Duration,
    rows: VecDeque<Vec<u8>>,
    /// What has come of the row that is not ended yet.
    tail: Vec<u8>,
}

impl<'fd> Requests<'fd> {
    #[must_use]
    pub fn new(source: BorrowedFd<'fd>, idle: Duration) -> Self {
        Self { source, idle, rows: VecDeque::new(), tail: Vec::new() }
    }

    /// Whether something can be read before nobody has asked for `idle`.
    fn asked(&self) -> bool {
        let until = Instant::now().checked_add(self.idle);
        loop {
            let left = until.map_or(self.idle, |until| until.saturating_duration_since(Instant::now()));
            let left = Timespec::try_from(left).ok();
            let mut wanted = [PollFd::new(&self.source, PollFlags::IN)];
            match poll(&mut wanted, left.as_ref()) {
                Ok(ready) => return ready > 0,
                Err(Errno::INTR) => {}
                Err(_broken) => return false,
            }
        }
    }
}

impl Iterator for Requests<'_> {
    type Item = Vec<u8>;

    fn next(&mut self) -> Option<Vec<u8>> {
        loop {
            if let Some(row) = self.rows.pop_front() {
                return Some(row);
            }
            if !self.asked() {
                return None;
            }
            let mut chunk = [0_u8; 1 << 16];
            let count = loop {
                match read(self.source, &mut chunk[..]) {
                    Err(Errno::INTR) => {}
                    other => break other.unwrap_or(0),
                }
            };
            if count == 0 {
                return None;
            }
            let mut pieces = chunk.get(..count).unwrap_or_default().split(|byte| *byte == b'\n');
            if let Some(first) = pieces.next() {
                self.tail.extend_from_slice(first);
            }
            for piece in pieces {
                self.rows.push_back(std::mem::replace(&mut self.tail, piece.to_vec()));
            }
        }
    }
}

/// What a program writes. It gets no stdin: ffmpeg reads whatever is there, and that would be the next request.
///
/// # Errors
/// The words of what went wrong: it was not started, took longer than 300 s, or ended with another status than 0.
pub fn output(argv: Vec<OsString>) -> Result<Vec<u8>, String> {
    let spec = CollectSpec { command: CommandSpec { argv, ..CommandSpec::default() }, timeout: Some(PATIENCE), ..CollectSpec::default() };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|error| error.to_string())?;
    let done = runtime.block_on(collect(&spec)).map_err(|error| match error.kind() {
        OutError::Timeout { .. } => format!("{} timed out after {} seconds", named(&spec), PATIENCE.as_secs()),
        OutError::InvalidArg
        | OutError::NotFound
        | OutError::NotExecutable
        | OutError::Cancelled
        | OutError::Decode
        | OutError::HelperEnded
        | OutError::HelperError(_)
        | OutError::Spawn(_)
        | OutError::Context { .. } => format!("{}: {error}", named(&spec)),
    })?;
    if !done.exit.ok() {
        return Err(format!("{} returned non-zero exit status {}.", named(&spec), done.exit.python_rc()));
    }
    Ok(match done.stdout {
        Some(OutputData::Bytes(bytes) | OutputData::OsBytes(bytes)) => bytes,
        Some(OutputData::Text(text)) => text.into_bytes(),
        None => Vec::new(),
    })
}

fn named(spec: &CollectSpec) -> String {
    let words: Vec<String> = spec.command.argv.iter().map(|word| velody_logic::py::text::repr_str(&word.to_string_lossy())).collect();
    format!("Command '[{}]'", words.join(", "))
}
