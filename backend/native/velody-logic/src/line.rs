//! Accept and serve one HTTP/1 request per socket, for the native stage and bridge.
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use std::io;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep};

const ACCEPT_RETRY: Duration = Duration::from_millis(100);
const ACCEPT_LOG_EVERY: Duration = Duration::from_secs(1);

pub async fn accept<F: Future<Output = ()> + Send + 'static>(
    listener: TcpListener,
    handle: impl Fn(TcpStream, SocketAddr) -> F,
    log: impl Fn(&io::Error),
) {
    let mut open = JoinSet::new();
    let take = |stream, peer| {
        open.spawn(handle(stream, peer));
        while let Some(done) = open.try_join_next() {
            if let Err(died) = done {
                log(&io::Error::other(died));
            }
        }
    };
    accept_each(listener, take, &log).await;
}

/// The same for a server whose connections are tasks of its own, as those of a loop thread: `take` starts one.
/// A message goes out when it is written, as asyncio does it: held back until the one before is confirmed, a short one comes 40 ms late.
pub async fn accept_each(listener: TcpListener, mut take: impl FnMut(TcpStream, SocketAddr), log: impl Fn(&io::Error)) {
    let mut logged: Option<Instant> = None;
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                if let Err(error) = stream.set_nodelay(true) {
                    log(&error);
                }
                take(stream, peer);
            }
            Err(error) => {
                // A dead listener cannot recover; transient errors (including EMFILE) retry.
                if matches!(error.raw_os_error(), Some(libc::EBADF | libc::EINVAL | libc::ENOTSOCK)) {
                    return;
                }
                if logged.is_none_or(|at| at.elapsed() >= ACCEPT_LOG_EVERY) {
                    log(&error);
                    logged = Some(Instant::now());
                }
                sleep(ACCEPT_RETRY).await;
            }
        }
    }
}

pub fn builder(idle: Duration, max_head: usize) -> http1::Builder {
    let mut builder = http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(idle)
        .max_buf_size(max_head.max(8192))
        .max_header_size(max_head)
        .keep_alive(false)
        .half_close(true)
        .auto_date_header(false);
    builder
}

pub fn io(stream: impl AsyncRead + AsyncWrite + Unpin) -> TokioIo<impl AsyncRead + AsyncWrite + Unpin> {
    TokioIo::new(stream)
}
