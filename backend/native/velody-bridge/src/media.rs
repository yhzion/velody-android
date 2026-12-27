//! A cached song: find it by id, then stream the requested span from the one file opened by name, with no time limit on playback.

use http_body_util::BodyExt;
use hyper::body::{Body, Bytes, Frame};
use hyper::header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, HeaderValue};
use hyper::http::{Response, StatusCode};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, Take};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::blocking;
use crate::http::{self, Answer, NOT_FOUND};

const CHUNK: usize = 64 * 1024;
// At most 256 media jobs at once, from lookup through close, including paused streams and stuck I/O.
// With no slot, the request closes without an answer rather than queueing another blocking job.
static MEDIA_IO: Semaphore = Semaphore::const_new(256);

/// `/media/<id>[.<ext>]`: 404 if the id finds no file; if a file then fails to open, close the line as today's exception does.
pub(crate) async fn send(rest: &str, range: Option<&[u8]>, music: &Path) -> Result<Response<Answer>, io::Error> {
    let Some(id) = id(rest) else { return missing() };
    let prefix = format!("{id}.");
    let music = music.to_owned();
    let ranged = range.is_some_and(|value| !value.is_empty());
    // A nonempty Range still selects 206 even when its value names no usable span.
    let range = range.map(String::from_utf8_lossy).unwrap_or_default().into_owned();
    let (send_head, head) = oneshot::channel();
    let (send_body, body) = mpsc::channel(1);
    blocking(&MEDIA_IO, move || match open(&music, &prefix, &range) {
        Ok(Some((kind, file, size, start, end))) => {
            if send_head.send(Ok(Some((kind, file.limit(), size, start, end)))).is_ok() {
                stream(file, send_body);
            }
        }
        other => {
            drop(send_head.send(other.map(|_| None)));
        }
    })?;
    let Some((kind, length, size, start, end)) = head.await.map_err(io::Error::other)?? else { return missing() };
    let code = if ranged { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK };
    let mut response = http::head(code, kind, Song(body).boxed())?;
    let headers = response.headers_mut();
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if ranged {
        headers.insert(CONTENT_RANGE, header(&format!("bytes {start}-{end}/{size}"))?);
    }
    headers.insert(CONTENT_LENGTH, header(&length.to_string())?);
    Ok(response)
}

type Opened = (&'static str, Take<File>, u64, u64, i128);

/// Take the first regular file named `<id>.<anything>` in directory iteration order, as today's `glob` lists it.
/// If the directory cannot be read, there is no match. Once opened, use the handle for size, seek, and reads.
fn open(music: &Path, prefix: &str, range: &str) -> io::Result<Option<Opened>> {
    let Ok(entries) = std::fs::read_dir(music) else { return Ok(None) };
    let target = entries
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(prefix.as_bytes())) && path.is_file());
    let Some(target) = target else { return Ok(None) };
    // The name may have changed since lookup: do not wait for a FIFO writer or serve a directory.
    let mut file = OpenOptions::new().read(true).custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY).open(&target)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("the opened cache entry is not a file"));
    }
    let size = meta.len();
    let (start, end) = span(size, range);
    if start > 0 && (start as i128) <= end {
        file.seek(io::SeekFrom::Start(start))?;
    }
    Ok(Some((kind(&target), file.take(length(start, end)), size, start, end)))
}

/// The id ends at the first `?` or `.` after `/media/`: 6 to 20 of `[A-Za-z0-9_-]`, never a `velody-pod-` id.
fn id(rest: &str) -> Option<&str> {
    let id = rest.split(['?', '.']).next().unwrap_or(rest);
    let fits = (6..=20).contains(&id.len())
        && !id.starts_with("velody-pod-")
        && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    fits.then_some(id)
}

fn missing() -> io::Result<Response<Answer>> {
    http::head(StatusCode::NOT_FOUND, "application/json", http::full(NOT_FOUND))
}

/// Keep the cache's content types: `audio/mpeg` for an mp3, `audio/mp4` otherwise.
fn kind(path: &Path) -> &'static str {
    let mp3 = path.file_name().is_some_and(|name| name.as_encoded_bytes().to_ascii_lowercase().ends_with(b".mp3"));
    if mp3 { "audio/mpeg" } else { "audio/mp4" }
}

/// Match today's `bytes=(\d*)-(\d*)` at the start of the value. Without an immediate dash, or with both sides empty,
/// send the whole file. Huge numbers saturate, and an empty file ends at -1.
fn span(size: u64, value: &str) -> (u64, i128) {
    let end = (size as i128).saturating_sub(1);
    let (first, rest) = digits(value.strip_prefix("bytes=").unwrap_or(""));
    let (first, last) = match rest.strip_prefix('-') {
        Some(after) => (first, digits(after).0),
        None => ("", ""),
    };
    if first.is_empty() {
        return (if last.is_empty() { 0 } else { size.saturating_sub(number(last)) }, end);
    }
    let end = if last.is_empty() { end } else { (number(last) as i128).min(end) };
    (number(first), end)
}

/// Send `start` through `end` inclusive, or nothing when the end is before the start. The wire length is never negative.
fn length(start: u64, end: i128) -> u64 {
    let count = end.saturating_sub(start as i128).saturating_add(1).max(0);
    u64::try_from(count).unwrap_or(0)
}

fn digits(text: &str) -> (&str, &str) {
    text.split_at(text.bytes().take_while(|byte| byte.is_ascii_digit()).count())
}

fn header(value: &str) -> io::Result<HeaderValue> {
    HeaderValue::from_str(value).map_err(io::Error::other)
}

fn number(text: &str) -> u64 {
    text.parse().unwrap_or(u64::MAX)
}

type Chunk = io::Result<Frame<Bytes>>;
/// Pass 64 KiB chunks through a one-slot channel, so a slow caller cannot make us buffer the whole song.
struct Song(mpsc::Receiver<Chunk>);

impl Body for Song {
    type Data = Bytes;
    type Error = io::Error;
    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Chunk>> {
        self.0.poll_recv(cx)
    }
}

// One blocking thread owns the file from open through close, since any of those operations can wait.
// It stays with the song through playback pauses, waiting for channel space instead of reading ahead.
// Dropping the response wakes a blocked send; a stuck syscall keeps its slot until it returns.
fn stream(mut file: Take<File>, send: mpsc::Sender<Chunk>) {
    while file.limit() > 0 && !send.is_closed() {
        let mut chunk = vec![0; CHUNK.min(usize::try_from(file.limit()).unwrap_or(usize::MAX))];
        let n = match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) => {
                drop(send.blocking_send(Err(error)));
                break;
            }
        };
        chunk.truncate(n);
        if send.blocking_send(Ok(Frame::data(Bytes::from(chunk)))).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_come_out_as_today_works_them_out() {
        for (value, size, want) in [
            ("", 64, (0, 63, 64)),
            ("bytes=2-6", 64, (2, 6, 5)),
            ("bytes=10-", 64, (10, 63, 54)),
            ("bytes=-4", 64, (60, 63, 4)),
            ("bytes=-999", 64, (0, 63, 64)),
            ("bytes=0-1,3-4", 64, (0, 1, 2)),
            ("bytes=", 64, (0, 63, 64)),
            ("bytes=-", 64, (0, 63, 64)),
            ("bytes=2 - 6", 64, (0, 63, 64)),
            ("bytes=2--6", 64, (2, 63, 62)),
            ("bytes=007-010", 64, (7, 10, 4)),
            ("bytes=64-", 64, (64, 63, 0)),
            ("bytes=30-20", 64, (30, 20, 0)),
            ("bytes=99999999999999999999-", 64, (u64::MAX, 63, 0)),
            ("bytes=5-9", 0, (5, -1, 0)),
        ] {
            let (start, end) = span(size, value);
            assert_eq!((start, end, length(start, end)), want, "{value:?} on {size}");
        }
    }

    #[test]
    fn the_id_rule() {
        for (rest, want) in [("AbCdEfGh1234.m4a", "AbCdEfGh1234"), ("AbCdEfGh1234.a.b.c", "AbCdEfGh1234"), ("zz-zz_zz-99", "zz-zz_zz-99")] {
            assert_eq!(id(rest), Some(want));
        }
        for rest in ["velody-pod-abc123", "short", "aaaaaaaaaaaaaaaaaaaaa", "Ab%43dEfGh1234", "AbCdEfGh12\u{ff}"] {
            assert_eq!(id(rest), None, "{rest}");
        }
    }
}
