//! `helper.py`: how a resident program takes its requests, and how it answers.

use std::io::{self, BufRead, Write};
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Duration;
use velody_logic::sys;

/// The rows on stdin, one by one, until nobody has asked for `idle`. A thread of its own reads, so that waiting can have
/// an end; only what reads here reads stdin.
pub(crate) struct Requests {
    rows: Receiver<Vec<u8>>,
    idle: Duration,
}

impl Requests {
    pub(crate) fn new(idle: Duration) -> Result<Self, String> {
        let (tell, rows) = sync_channel(16);
        sys::thread_named("requests", move || {
            let mut stdin = io::stdin().lock();
            loop {
                let mut row = Vec::new();
                // A last row without its end was never sent whole.
                if stdin.read_until(b'\n', &mut row).is_err() || row.pop() != Some(b'\n') || tell.send(row).is_err() {
                    return;
                }
            }
        })
        .map_err(|why| why.to_string())?;
        Ok(Self { rows, idle })
    }
}

impl Iterator for Requests {
    type Item = Vec<u8>;

    fn next(&mut self) -> Option<Vec<u8>> {
        self.rows.recv_timeout(self.idle).ok()
    }
}

/// One line of the answer. Nobody to hear it is the end of the program.
pub(crate) fn say(line: &str) -> Result<(), String> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}").and_then(|()| out.flush()).map_err(|why| format!("nobody hears: {why}"))
}
