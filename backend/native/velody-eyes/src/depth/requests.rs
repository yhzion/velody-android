//! `helper.requests`: the idle interval starts afresh even when a read ends midway through a request.

use std::io::{self, BufRead};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Duration;
use velody_logic::sys;

pub(super) fn requests(idle: Duration) -> Result<impl Iterator<Item = Vec<u8>>, String> {
    let (tell, events) = sync_channel(16);
    sys::thread_named("requests", move || read(io::stdin().lock(), tell)).map_err(|why| why.to_string())?;
    Ok(std::iter::from_fn(move || events.recv_timeout(idle).ok()).flatten())
}

/// `None` wakes the waiter without answering an unfinished line. EOF discards that line.
fn read(mut source: impl BufRead, tell: SyncSender<Option<Vec<u8>>>) {
    let mut waiting = Vec::new();
    loop {
        let bytes = match source.fill_buf() {
            Ok([]) => return,
            Ok(bytes) => bytes,
            Err(why) if why.kind() == io::ErrorKind::Interrupted => continue,
            Err(_broken) => return,
        };
        let count = bytes.len();
        for piece in bytes.split_inclusive(|&b| b == b'\n') {
            let end = piece.strip_suffix(b"\n");
            waiting.extend_from_slice(end.unwrap_or(piece));
            if tell.send(end.map(|_| std::mem::take(&mut waiting))).is_err() {
                return;
            }
        }
        source.consume(count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_reads_wake_the_waiter_but_only_newlines_ask_for_replies() {
        // Four bytes per read: one split row, two endings together, CRLF, then EOF in a row.
        let source = io::BufReader::with_capacity(4, b"abcdef\n\nxy\r\ntail".as_slice());
        let (tell, events) = sync_channel(16);
        read(source, tell);
        assert_eq!(
            events.into_iter().collect::<Vec<_>>(),
            [None, Some(b"abcdef".to_vec()), Some(Vec::new()), Some(b"xy\r".to_vec()), None]
        );
    }
}
