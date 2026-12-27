//! Hyper normalizes an identical second Content-Length and discards it beside
//! Transfer-Encoding. Remember the framing verdict before that information is lost.

use std::collections::VecDeque;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::{Sleep, sleep};

pub(crate) const WIRE_HEAD: usize = 32 * 1024;
const WRITE_WAIT: Duration = Duration::from_secs(5);

pub(crate) struct Verdicts(Mutex<VecDeque<bool>>);

impl Verdicts {
    pub(crate) fn next(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .unwrap_or(false)
    }
}

pub(crate) struct Wire {
    stream: TcpStream,
    scan: Scan,
    verdicts: Arc<Verdicts>,
    stalled: Option<Pin<Box<Sleep>>>,
}

pub(crate) fn observe(stream: TcpStream) -> (Wire, Arc<Verdicts>) {
    let verdicts = Arc::new(Verdicts(Mutex::new(VecDeque::new())));
    (
        Wire {
            stream,
            scan: Scan::Head(Vec::new()),
            verdicts: Arc::clone(&verdicts),
            stalled: None,
        },
        verdicts,
    )
}

/// Skip bodies to find subsequent heads on a kept connection. Hyper still parses
/// every request; this observer never supplies bytes, lengths or fields to it.
enum Scan {
    Head(Vec<u8>),
    Body(u64, bool),
    ChunkLine(Vec<u8>),
    ChunkEnd(u8),
    Trailer(Vec<u8>),
    End,
}

fn head() -> Scan {
    Scan::Head(Vec::new())
}

fn framing(bytes: &[u8]) -> (bool, bool, u64) {
    let (mut chunked, mut length) = (false, None);
    for line in bytes.split(|&b| b == b'\n').skip(1) {
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            continue;
        };
        let (name, value) = (&line[..colon], line[colon + 1..].trim_ascii());
        if name.eq_ignore_ascii_case(b"transfer-encoding") {
            // Only chunked is supported; transfer codings such as gzip stay refused.
            if chunked || !value.eq_ignore_ascii_case(b"chunked") {
                return (false, false, 0);
            }
            chunked = true;
        } else if name.eq_ignore_ascii_case(b"content-length") {
            let value = std::str::from_utf8(value)
                .ok()
                .and_then(|v| v.parse::<u64>().ok());
            if length.is_some() || value.is_none() {
                return (false, false, 0);
            }
            length = value;
        }
    }
    (!chunked || length.is_none(), chunked, length.unwrap_or(0))
}

impl Scan {
    fn feed(&mut self, mut bytes: &[u8], verdicts: &Verdicts) {
        while let Some((&b, rest)) = bytes.split_first() {
            if let Self::Body(left, chunk) = self {
                let n = (*left).min(bytes.len() as u64) as usize;
                *left -= n as u64;
                bytes = &bytes[n..];
                if *left == 0 {
                    *self = if *chunk { Self::ChunkEnd(0) } else { head() };
                }
                continue;
            }
            bytes = rest;
            match self {
                Self::Head(line) => {
                    line.push(b);
                    if matches!(line.as_slice(), b"\r\n" | b"\n") {
                        line.clear();
                        continue;
                    }
                    if line.len() > WIRE_HEAD {
                        *self = Self::End;
                    } else if line.ends_with(b"\n\n") || line.ends_with(b"\n\r\n") {
                        let (ok, chunk, len) = framing(line);
                        verdicts
                            .0
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push_back(ok);
                        *self = if !ok {
                            Self::End
                        } else if chunk {
                            Self::ChunkLine(Vec::new())
                        } else if len == 0 {
                            head()
                        } else {
                            Self::Body(len, false)
                        };
                    }
                }
                Self::ChunkLine(line) => {
                    line.push(b);
                    if line.len() > WIRE_HEAD {
                        *self = Self::End;
                    } else if line.ends_with(b"\r\n") {
                        let n = line
                            .split(|&b| b == b';')
                            .next()
                            .and_then(|s| std::str::from_utf8(s.trim_ascii()).ok())
                            .and_then(|s| u64::from_str_radix(s, 16).ok());
                        *self = match n {
                            Some(0) => Self::Trailer(Vec::new()),
                            Some(n) => Self::Body(n, true),
                            None => Self::End,
                        };
                    }
                }
                Self::ChunkEnd(n) => match (*n, b) {
                    (0, b'\r') => *n = 1,
                    (1, b'\n') => *self = Self::ChunkLine(Vec::new()),
                    _ => *self = Self::End,
                },
                Self::Trailer(line) => {
                    line.push(b);
                    if line.len() > WIRE_HEAD {
                        *self = Self::End;
                    } else if line.ends_with(b"\r\n") {
                        if line.len() == 2 {
                            *self = head();
                        } else {
                            line.clear();
                        }
                    }
                }
                Self::End | Self::Body(..) => return,
            }
        }
    }
}

impl AsyncRead for Wire {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let start = buf.filled().len();
        ready!(Pin::new(&mut self.stream).poll_read(cx, buf))?;
        let wire = &mut *self;
        wire.scan.feed(&buf.filled()[start..], &wire.verdicts);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Wire {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.stream).poll_write(cx, buf);
        if result.is_ready() {
            self.stalled = None;
            return result;
        }
        // A client that stops taking bytes gives its place back. Idle connections
        // have no write timer; the header timer takes care of them.
        let timer = self
            .stalled
            .get_or_insert_with(|| Box::pin(sleep(WRITE_WAIT)));
        if timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
        }
        Poll::Pending
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_framing_again_after_a_chunked_request() {
        let verdicts = Verdicts(Mutex::default());
        let mut scan = head();
        let wire = b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n\
                     4;x=y\r\n\r\n\r\n\r\n0\r\nX-End: yes\r\n\r\n\
                     GET / HTTP/1.1\r\nContent-Length: 0\r\ncontent-length: 0\r\n\r\n";
        for byte in wire {
            scan.feed(std::slice::from_ref(byte), &verdicts);
        }
        assert!(verdicts.next());
        assert!(!verdicts.next());
    }
}
