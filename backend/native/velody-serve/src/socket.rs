//! One WebSocket line of a server on the loop thread, behaving as the `websockets` library (15.0.1, asyncio server) does
//! under today's servers: no compression, keepalive pings, 16 messages read ahead, a closing handshake with an end, and
//! its close codes (1000 and 1011 are the caller's to say; 1002, 1007, 1009 and the 1011 of a silent peer are said here).

use std::cell::{Cell, RefCell};
use std::fmt;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use futures_util::future::LocalBoxFuture;
use futures_util::stream::SplitStream;
use futures_util::{Sink, SinkExt as _, StreamExt as _};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio::sync::{Notify, mpsc};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::error::{CapacityError, ProtocolError};
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Role, WebSocketConfig};
pub use tokio_tungstenite::tungstenite::{Bytes, Utf8Bytes};
use tokio_tungstenite::tungstenite::{Error, Message};
use velody_logic::sys;

use crate::{Cancel, Clock, TaskSet, Turnstile, until};

/// `max_queue`: so many messages are read ahead of the one that is handled.
const READ_AHEAD: usize = 16;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// A larger message closes the line with 1009.
    pub max_message: usize,
    /// Seconds from a pong to the next ping.
    pub ping_every: f64,
    /// A ping that is not answered for so long closes the line with 1011.
    pub ping_timeout: f64,
    /// So long the closing handshake may take; then the line is cut.
    pub close_timeout: f64,
}

impl Limits {
    /// The library's own times.
    #[must_use]
    pub const fn new(max_message: usize) -> Self {
        Self { max_message, ping_every: 20.0, ping_timeout: 20.0, close_timeout: 10.0 }
    }
}

/// What travels on a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    Text(Utf8Bytes),
    Binary(Bytes),
}

impl From<String> for Data {
    fn from(text: String) -> Self {
        Self::Text(text.into())
    }
}

/// The line takes nothing any more: `ConnectionClosed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gone;

impl fmt::Display for Gone {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("the line is closed")
    }
}

impl std::error::Error for Gone {}

/// The close frames of a line, for the log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ended {
    /// Code and reason from the peer; 1005 when its frame had none.
    pub received: Option<(u16, String)>,
    pub sent: Option<(u16, String)>,
    /// The peer began the closing.
    pub peer_first: bool,
}

type Writer = Pin<Box<dyn Sink<Message, Error = Error>>>;

struct Line {
    /// `None` while one sender has it, and for good once the line is dead.
    sink: RefCell<Option<Writer>>,
    turn: Turnstile,
    /// A close frame is on its way, one way or the other.
    closing: Cancel,
    /// Nothing is read or written any more.
    dead: Cancel,
    ended: RefCell<Ended>,
    ping: Cell<u32>,
    pong: Notify,
    limits: Limits,
    clock: Clock,
    tasks: TaskSet,
}

/// The side that writes. A clone is the same line; frames leave in the order of the calls.
#[derive(Clone)]
pub struct Sender(Rc<Line>);

impl fmt::Debug for Sender {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Sender")
    }
}

/// The sink, while one sender has it: it goes back however that sender stops, unless the line has died meanwhile.
struct Held<'a> {
    line: &'a Line,
    sink: Option<Writer>,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        if !self.line.dead.is_cancelled() {
            *self.line.sink.borrow_mut() = self.sink.take();
        }
    }
}

/// A message on its way. As with a transport, it is written although its sender has gone meanwhile.
struct Going {
    line: Rc<Line>,
    work: Option<LocalBoxFuture<'static, Result<(), Gone>>>,
}

impl Going {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Gone>> {
        let Some(work) = &mut self.work else { return Poll::Ready(Err(Gone)) };
        let written = std::task::ready!(work.as_mut().poll(cx));
        self.work = None;
        Poll::Ready(written)
    }
}

impl Drop for Going {
    fn drop(&mut self) {
        if let Some(work) = self.work.take()
            && !self.line.dead.is_cancelled()
        {
            self.line.tasks.spawn("socket rest", |cancel| async move {
                until(&cancel, work).await?.unwrap_or_default();
                Ok(())
            });
        }
    }
}

impl Sender {
    /// Sends one message and waits for as long as the peer takes it. The place among the senders is taken at the call.
    pub fn send(&self, data: Data) -> impl Future<Output = Result<(), Gone>> + use<'_> {
        self.write(match data {
            Data::Text(text) => Message::Text(text),
            Data::Binary(bytes) => Message::Binary(bytes),
        })
    }

    /// Sends, but a line that takes nothing for `seconds` belongs to nobody any more: it is cut. Whether it has taken it.
    pub fn pass_on(&self, seconds: f64, data: Data) -> impl Future<Output = bool> + use<'_> {
        let sent = self.send(data);
        async move {
            if let Ok(sent) = self.0.clock.timeout(seconds, sent).await {
                sent.is_ok()
            } else {
                self.abort();
                false
            }
        }
    }

    fn write(&self, message: Message) -> impl Future<Output = Result<(), Gone>> + use<'_> {
        let (turn, line) = (self.0.turn.enter(), Rc::clone(&self.0));
        let work = async move {
            let _turn = turn.await;
            let sink = line.sink.borrow_mut().take().ok_or(Gone)?;
            let mut held = Held { line: &line, sink: Some(sink) };
            held.sink.as_mut().ok_or(Gone)?.send(message).await.map_err(|_gone| Gone)
        };
        let mut going = Going { line: Rc::clone(&self.0), work: Some(Box::pin(work)) };
        async move {
            let written = until(&self.0.dead, std::future::poll_fn(|cx| going.poll(cx))).await;
            written.unwrap_or(Err(Gone))
        }
    }

    /// The closing handshake; returns when the line is closed, at the latest after `close_timeout`. Does nothing but wait
    /// when a close is on its way already.
    pub async fn close(&self, code: u16, reason: &str) {
        let line = &self.0;
        let done = async {
            if !line.closing.is_cancelled() {
                self.say_close(code, reason.to_owned()).await;
            }
            line.dead.cancelled().await;
        };
        if line.clock.timeout(line.limits.close_timeout, done).await.is_err() {
            self.abort();
        }
    }

    async fn say_close(&self, code: u16, reason: String) {
        self.0.closing.cancel();
        self.0.ended.borrow_mut().sent = Some((code, reason.clone()));
        if self.write(Message::Close(Some(CloseFrame { code: code.into(), reason: reason.into() }))).await.is_err() {
            self.0.ended.borrow_mut().sent = None;
        }
    }

    /// `transport.abort()`: the line is cut now, without a word.
    pub fn abort(&self) {
        self.0.closing.cancel();
        self.0.dead.cancel();
        let sink = self.0.sink.borrow_mut().take();
        drop(sink);
    }

    /// Whether both write to the same line.
    #[must_use]
    pub fn is(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    #[must_use]
    pub fn ended(&self) -> Ended {
        self.0.ended.borrow().clone()
    }
}

/// The side that reads.
#[derive(Debug)]
pub struct Incoming(mpsc::Receiver<Data>);

impl Incoming {
    /// The next message, in the order they came; `None` when the line has ended.
    pub async fn recv(&mut self) -> Option<Data> {
        self.0.recv().await
    }
}

/// The server's side of a line whose opening is done, with its reading and its pings under way. The caller closes it
/// when its handler is over; `parent` ends both tasks and drops the line without a word. Only inside a `LocalSet`.
pub async fn open<S: AsyncRead + AsyncWrite + Unpin + 'static>(io: S, limits: Limits, clock: Clock, parent: &Cancel) -> (Sender, Incoming) {
    let config =
        WebSocketConfig::default().max_message_size(Some(limits.max_message)).max_frame_size(Some(limits.max_message)).write_buffer_size(0);
    let raw = Shared(Rc::new(RefCell::new(io)));
    let (sink, stream) = WebSocketStream::from_raw_socket(Shared(Rc::clone(&raw.0)), Role::Server, Some(config)).await.split();
    let dead = parent.child_token();
    let sink: Writer = Box::pin(sink);
    let line = Rc::new(Line {
        sink: RefCell::new(Some(sink)),
        turn: Turnstile::default(),
        closing: dead.child_token(),
        tasks: TaskSet::new(&dead, sys::report),
        dead,
        ended: RefCell::default(),
        ping: Cell::new(0),
        pong: Notify::new(),
        limits,
        clock,
    });
    let (into, incoming) = mpsc::channel(READ_AHEAD);
    let sender = Sender(line);
    let reader = sender.clone();
    sender.0.tasks.spawn("socket reader", |cancel| async move {
        until(&cancel, Box::pin(read(&reader, stream, raw, into))).await?;
        Ok(())
    });
    let pinger = sender.clone();
    sender.0.tasks.spawn("socket keepalive", |cancel| async move {
        until(&cancel, keepalive(&pinger)).await?;
        Ok(())
    });
    (sender, Incoming(incoming))
}

async fn read<S: AsyncRead + AsyncWrite + Unpin>(
    sender: &Sender,
    mut stream: SplitStream<WebSocketStream<Shared<S>>>,
    mut raw: Shared<S>,
    into: mpsc::Sender<Data>,
) {
    let line = &sender.0;
    let failed = loop {
        let Some(next) = stream.next().await else { break None };
        match next {
            Ok(Message::Text(text)) => forward(line, &into, Data::Text(text)).await,
            Ok(Message::Binary(bytes)) => forward(line, &into, Data::Binary(bytes)).await,
            Ok(Message::Pong(said)) => {
                if said.as_ref() == line.ping.get().to_be_bytes() {
                    line.pong.notify_one();
                }
            }
            // A ping is answered by the library as the reading goes on.
            Ok(Message::Ping(_) | Message::Frame(_)) => {}
            Ok(Message::Close(frame)) => heard(line, frame),
            Err(Error::Capacity(CapacityError::MessageTooLong { size, max_size })) => {
                break Some((1009, format!("frame with {size} bytes exceeds limit of {max_size} bytes")));
            }
            Err(Error::Utf8(why)) => break Some((1007, why)),
            Err(Error::Protocol(ProtocolError::ResetWithoutClosingHandshake)) => break None,
            Err(Error::Protocol(why)) => break Some((1002, why.to_string())),
            Err(_) => break None,
        }
    };
    if let Some((code, reason)) = failed {
        // As the library fails a line: say why, end our side, and take what still comes, so that the peer reads the close
        // and not a reset.
        let leave = async {
            sender.say_close(code, reason).await;
            if raw.shutdown().await.is_ok() {
                let mut rest = [0; 4096];
                while matches!(raw.read(&mut rest).await, Ok(1..)) {}
            }
        };
        let _late = line.clock.timeout(line.limits.close_timeout, leave).await;
    }
    sender.abort();
}

/// While the line is open a full queue holds the reading back; once it closes, what finds no room is dropped, so that the
/// peer's close is still read.
async fn forward(line: &Line, into: &mpsc::Sender<Data>, data: Data) {
    if let Ok(Ok(room)) = until(&line.closing, into.reserve()).await {
        room.send(data);
    } else {
        drop(into.try_send(data));
    }
}

fn heard(line: &Line, frame: Option<CloseFrame>) {
    let said = frame.map_or((1005, String::new()), |frame| (frame.code.into(), frame.reason.to_string()));
    let mut ended = line.ended.borrow_mut();
    if ended.sent.is_none() {
        ended.peer_first = true;
        // The library answers with what it was told.
        ended.sent = Some(said.clone());
    }
    ended.received = Some(said);
    line.closing.cancel();
}

/// As the library's: a ping, then its pong within the time, then the next one so long after the ping.
async fn keepalive(sender: &Sender) {
    let line = &sender.0;
    let mut latency = 0.0;
    loop {
        line.clock.sleep(line.limits.ping_every - latency).await;
        let number = line.ping.get().wrapping_add(1);
        line.ping.set(number);
        if sender.write(Message::Ping(Bytes::copy_from_slice(&number.to_be_bytes()))).await.is_err() {
            return;
        }
        let asked = line.clock.mono();
        if line.clock.timeout(line.limits.ping_timeout, line.pong.notified()).await.is_err() {
            sender.close(1011, "keepalive ping timeout").await;
            return;
        }
        latency = line.clock.mono() - asked;
    }
}

/// The stream under the library, kept within reach for a line that has failed.
struct Shared<S>(Rc<RefCell<S>>);

impl<S: AsyncRead + Unpin> AsyncRead for Shared<S> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut *self.0.borrow_mut()).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Shared<S> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut *self.0.borrow_mut()).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut *self.0.borrow_mut()).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut *self.0.borrow_mut()).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{DuplexStream, duplex};
    use tokio::task::LocalSet;

    type Peer = WebSocketStream<DuplexStream>;

    async fn pair(room: usize) -> (Sender, Incoming, Peer) {
        let (ours, theirs) = duplex(room);
        let (sender, incoming) = open(ours, Limits::new(1 << 10), Clock::by_hand(100.0, 0.0), &Cancel::new()).await;
        (sender, incoming, WebSocketStream::from_raw_socket(theirs, Role::Client, None).await)
    }

    async fn run<T>(test: impl Future<Output = T>) -> T {
        LocalSet::new().run_until(test).await
    }

    async fn closed_with(peer: &mut Peer) -> Option<u16> {
        while let Some(Ok(message)) = peer.next().await {
            if let Message::Close(frame) = message {
                return frame.map(|frame| frame.code.into());
            }
        }
        None
    }

    #[tokio::test(start_paused = true)]
    async fn what_is_too_large_or_no_text_is_answered_with_its_code() {
        run(async {
            let text_that_is_none = Message::Frame(tokio_tungstenite::tungstenite::protocol::frame::Frame::message(
                vec![0xff, 0xfe],
                tokio_tungstenite::tungstenite::protocol::frame::coding::OpCode::Data(
                    tokio_tungstenite::tungstenite::protocol::frame::coding::Data::Text,
                ),
                true,
            ));
            for (bad, code) in [(Message::Binary(vec![0; 2000].into()), 1009), (text_that_is_none, 1007)] {
                let (_sender, mut incoming, mut peer) = pair(1 << 16).await;
                peer.send(bad).await.unwrap();
                assert_eq!(closed_with(&mut peer).await, Some(code));
                assert_eq!(incoming.recv().await, None);
            }
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_line_that_takes_nothing_is_cut_after_the_limit() {
        run(async {
            let (sender, mut incoming, _peer) = pair(64).await;
            let clock = Clock::by_hand(0.0, 0.0);
            assert!(!sender.pass_on(3.0, Data::Text("x".repeat(500).into())).await);
            assert!((3.0..3.5).contains(&clock.mono()), "{}", clock.mono());
            assert_eq!(sender.send(Data::Text("y".into())).await, Err(Gone));
            assert_eq!(incoming.recv().await, None);
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_sender_that_is_dropped_while_it_waits_leaves_the_line_to_the_others() {
        run(async {
            let (sender, _incoming, mut peer) = pair(64).await;
            let clock = Clock::by_hand(0.0, 0.0);
            assert!(clock.timeout(1.0, sender.send(Data::Text("x".repeat(500).into()))).await.is_err());
            let after = sys::local({
                let sender = sender.clone();
                async move { sender.send(Data::Text("y".into())).await }
            });
            let first = peer.next().await.unwrap().unwrap();
            assert_eq!(first.len(), 500);
            assert_eq!(peer.next().await.unwrap().unwrap(), Message::Text("y".into()));
            assert_eq!(after.await.unwrap(), Ok(()));
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_answers_no_ping_is_closed_and_one_that_does_stays() {
        run(async {
            let clock = Clock::by_hand(0.0, 0.0);
            let (quiet, _incoming, mut peer) = pair(1 << 16).await;
            // A peer that reads answers each ping; this one reads for a while and then no more.
            assert!(clock.timeout(90.0, closed_with(&mut peer)).await.is_err());
            // The ping of second 100 is not read: at 120 the line is given up, and cut 10 s later.
            clock.sleep(35.0).await;
            assert_eq!(closed_with(&mut peer).await, Some(1011));
            assert_eq!(quiet.ended().sent, Some((1011, "keepalive ping timeout".to_owned())));
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_closing_is_waited_for_and_told_for_the_log() {
        run(async {
            let (sender, mut incoming, mut peer) = pair(1 << 16).await;
            let theirs = async {
                peer.send(Message::Text("last".into())).await.unwrap();
                let code = closed_with(&mut peer).await;
                while peer.next().await.is_some() {}
                drop(peer);
                code
            };
            let (code, ()) = futures_util::future::join(theirs, sender.close(1008, "whose?")).await;
            assert_eq!(code, Some(1008));
            assert_eq!(incoming.recv().await, Some(Data::Text("last".into())));
            assert_eq!(incoming.recv().await, None);
            let said = Some((1008, "whose?".to_owned()));
            assert_eq!(sender.ended(), Ended { received: said.clone(), sent: said, peer_first: false });
        })
        .await;
    }
}
