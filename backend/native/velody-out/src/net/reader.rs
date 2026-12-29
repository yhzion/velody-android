use super::OutError;
use std::{
    future::Future,
    io,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, ReadBuf},
    time::{Instant, Sleep, sleep, timeout_at},
};

pub(super) fn duration(seconds: f64) -> Result<Duration, OutError> {
    Duration::try_from_secs_f64(seconds)
        .ok()
        .filter(|d| *d <= Duration::from_secs(365 * 86400))
        .ok_or_else(|| OutError::Decode("invalid duration".into()))
}

pub(super) fn deadline(duration: Duration) -> Result<Instant, OutError> {
    Instant::now().checked_add(duration).ok_or_else(|| OutError::Decode("duration cannot be represented".into()))
}

#[derive(Clone, Copy)]
pub(super) struct Budget {
    pub idle: Duration,
    pub wall: Option<Instant>,
}

impl Budget {
    pub(crate) fn new(idle: f64, wall: Option<f64>) -> Result<Self, OutError> {
        Ok(Self { idle: duration(idle)?, wall: wall.map(duration).transpose()?.map(deadline).transpose()? })
    }

    pub(crate) async fn wall<T>(self, future: impl Future<Output = Result<T, OutError>>) -> Result<T, OutError> {
        if self.wall.is_some_and(|end| Instant::now() >= end) {
            return Err(OutError::Timeout("too slow".into()));
        }
        match self.wall {
            Some(end) => timeout_at(end, future).await.map_err(|_why| OutError::Timeout("too slow".into()))?,
            None => future.await,
        }
    }

    pub(crate) async fn step<T>(self, future: impl Future<Output = Result<T, OutError>>) -> Result<T, OutError> {
        let idle = deadline(self.idle)?;
        let end = self.wall.map_or(idle, |wall| wall.min(idle));
        timeout_at(end, future).await.map_err(|_why| OutError::Timeout("network idle".into()))?
    }
}

pub(super) fn io_error(error: io::Error) -> OutError {
    let kind = error.kind();
    if kind == io::ErrorKind::TimedOut {
        OutError::Timeout("network idle".into())
    } else if matches!(kind, io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof) {
        OutError::Incomplete("connection ended early".into())
    } else {
        OutError::Network(format!("I/O failed ({kind})"))
    }
}

pub(super) async fn control_line(reader: &mut (impl AsyncBufRead + Unpin), cap: usize) -> Result<Vec<u8>, OutError> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf().await.map_err(io_error)?;
        if available.is_empty() {
            return Err(OutError::Network("control connection closed".into()));
        }
        let end = available.iter().position(|byte| *byte == b'\n');
        let n = end.map_or(available.len(), |at| at.saturating_add(1));
        if line.len().saturating_add(n) > cap {
            return Err(OutError::TooLarge("control reply line is too large".into()));
        }
        line.extend(available.iter().take(n));
        reader.consume(n);
        if end.is_some() {
            return Ok(line);
        }
    }
}

/// Idle is measured at the byte stream, not the HTTP frame or a complete line.
/// Only start an idle clock while an operation needs the socket.
pub(super) struct IdleIo<T> {
    inner: T,
    idle: Option<Duration>,
    read: Option<Pin<Box<Sleep>>>,
    write: Option<Pin<Box<Sleep>>>,
}

impl<T> IdleIo<T> {
    pub(crate) fn new(inner: T, idle: Duration) -> Self {
        Self { inner, idle: Some(idle), read: None, write: None }
    }

    pub(crate) fn into_inner(self) -> T {
        self.inner
    }

    pub(crate) fn disable_timeout(&mut self) {
        self.idle = None;
        self.read = None;
        self.write = None;
    }
}

fn timed<T>(
    clock: &mut Option<Pin<Box<Sleep>>>,
    idle: Option<Duration>,
    cx: &mut Context<'_>,
    result: Poll<io::Result<T>>,
) -> Poll<io::Result<T>> {
    let Some(idle) = idle else {
        return result;
    };
    match result {
        Poll::Ready(_) => {
            *clock = None;
            result
        }
        Poll::Pending => {
            if clock.get_or_insert_with(|| Box::pin(sleep(idle))).as_mut().poll(cx).is_ready() {
                *clock = None;
                Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
            } else {
                Poll::Pending
            }
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for IdleIo<T> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let me = self.get_mut();
        let result = Pin::new(&mut me.inner).poll_read(cx, buf);
        timed(&mut me.read, me.idle, cx, result)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for IdleIo<T> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let me = self.get_mut();
        let result = Pin::new(&mut me.inner).poll_write(cx, buf);
        timed(&mut me.write, me.idle, cx, result)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let me = self.get_mut();
        let result = Pin::new(&mut me.inner).poll_flush(cx);
        timed(&mut me.write, me.idle, cx, result)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let me = self.get_mut();
        let result = Pin::new(&mut me.inner).poll_shutdown(cx);
        timed(&mut me.write, me.idle, cx, result)
    }
}
