//! The other end of a page's or the gateway's socket, as the courses play it: what is written is taken at once, then the
//! line may take its time to drain.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use velody_serve::socket::{self, Incoming, Limits, Sender};
use velody_serve::{Cancel, Clock};

/// What the line has taken is told to this.
pub(crate) type Said = Box<dyn Fn(String)>;

/// What the peer sends, in masked frames as a client's are, and then the end.
#[derive(Default)]
pub(crate) struct Input {
    bytes: RefCell<VecDeque<u8>>,
    over: Cell<bool>,
    waker: RefCell<Option<Waker>>,
}

impl Input {
    fn frame(&self, opcode: u8, payload: &[u8]) {
        let mut bytes = self.bytes.borrow_mut();
        bytes.push_back(0x80 | opcode);
        match u16::try_from(payload.len()) {
            Ok(length) if length < 126 => bytes.push_back(0x80 | length.to_be_bytes()[1]),
            Ok(length) => {
                bytes.push_back(0x80 | 126);
                bytes.extend(length.to_be_bytes());
            }
            Err(_) => {
                bytes.push_back(0x80 | 127);
                bytes.extend(u64::try_from(payload.len()).unwrap().to_be_bytes());
            }
        }
        bytes.extend([0; 4]);
        bytes.extend(payload);
        if let Some(waker) = self.waker.borrow_mut().take() {
            waker.wake();
        }
    }

    pub(crate) fn say(&self, text: &str) {
        self.frame(1, text.as_bytes());
    }

    /// The peer closes the line.
    pub(crate) fn close(&self) {
        self.frame(8, &1000u16.to_be_bytes());
        self.over.set(true);
    }
}

pub(crate) struct Line {
    pub link: Sender,
    pub input: Rc<Input>,
    pub slow: Rc<Cell<f64>>,
    /// The server has let the socket go.
    pub cut: Rc<Cell<bool>>,
    pub incoming: Incoming,
}

/// A true socket over a played stream; `over`: the course has ended and nothing more counts.
pub(crate) async fn line(clock: Clock, over: Rc<Cell<bool>>, said: Said) -> Line {
    let (slow, cut) = (Rc::new(Cell::new(0.0_f64)), Rc::new(Cell::new(false)));
    let input = Rc::<Input>::default();
    let from = Rc::clone(&input);
    let io = Fake { said, over, slow: Rc::clone(&slow), cut: Rc::clone(&cut), from, bytes: Vec::new(), draining: None };
    let limits = Limits { max_message: 1 << 22, ping_every: 1e9, ping_timeout: 1e9, close_timeout: 10.0 };
    let (link, incoming) = socket::open(io, limits, clock, &Cancel::new()).await;
    Line { link, input, slow, cut, incoming }
}

struct Fake {
    said: Said,
    over: Rc<Cell<bool>>,
    slow: Rc<Cell<f64>>,
    cut: Rc<Cell<bool>>,
    from: Rc<Input>,
    bytes: Vec<u8>,
    draining: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl Fake {
    /// Takes the whole frames off what has been written; a server's frames are not masked.
    fn frames(&mut self) {
        loop {
            let [first, second, ..] = self.bytes[..] else { return };
            let (head, length) = match second & 0x7f {
                126 => (4, self.bytes.get(2..4).map(|b| usize::from(u16::from_be_bytes(b.try_into().unwrap())))),
                127 => (10, self.bytes.get(2..10).map(|b| usize::try_from(u64::from_be_bytes(b.try_into().unwrap())).unwrap())),
                short => (2, Some(usize::from(short))),
            };
            let Some(end) = length.and_then(|length| length.checked_add(head)).filter(|end| *end <= self.bytes.len()) else { return };
            if first & 0x0f == 1 && !self.over.get() {
                (self.said)(String::from_utf8(self.bytes[head..end].to_vec()).unwrap());
            }
            self.bytes.drain(..end);
        }
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        if !self.over.get() {
            self.cut.set(true);
        }
    }
}

impl AsyncRead for Fake {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let mut bytes = self.from.bytes.borrow_mut();
        if bytes.is_empty() {
            if self.from.over.get() {
                return Poll::Ready(Ok(()));
            }
            *self.from.waker.borrow_mut() = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let take = bytes.len().min(buf.remaining());
        let (front, back) = bytes.as_slices();
        let first = take.min(front.len());
        buf.put_slice(&front[..first]);
        buf.put_slice(&back[..take.saturating_sub(first)]);
        bytes.drain(..take);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Fake {
    fn poll_write(mut self: Pin<&mut Self>, _: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.bytes.extend_from_slice(buf);
        self.frames();
        let slow = self.slow.get();
        if slow > 0.0 {
            self.draining = Some(Box::pin(tokio::time::sleep(Duration::from_secs_f64(slow))));
        }
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if let Some(draining) = &mut self.draining {
            std::task::ready!(draining.as_mut().poll(cx));
            self.draining = None;
        }
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
