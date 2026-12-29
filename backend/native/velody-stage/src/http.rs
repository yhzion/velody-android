use crate::{config::Config, loop_thread::ToLoop, serve};
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::body::{Bytes, Incoming};
use hyper::header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, TRANSFER_ENCODING};
use hyper::http::{Method, Request, Response, StatusCode};
use hyper::service::service_fn;
use std::io::{self, Cursor};
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, BufReader, ReadBuf};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::{Sleep, sleep, timeout};
use velody_logic::{line as transport, sys};

const HEAD_TIMEOUT: Duration = Duration::from_secs(240);
const WRITE_IDLE: Duration = Duration::from_secs(30);
const MAX_LINE: usize = 8192;
const MAX_HEADERS: usize = 128;

pub(crate) type Body = BoxBody<Bytes, io::Error>;
pub(crate) type Answer = io::Result<Response<Body>>;

pub(crate) struct Call {
    pub target: Arc<[u8]>,
    pub peer: IpAddr,
    pub headers: HeaderMap,
}

impl Call {
    pub(crate) fn one(&self, name: impl hyper::header::AsHeaderName) -> Result<Option<&str>, Duplicate> {
        let all = self.headers.get_all(name);
        let mut all = all.iter();
        let first = all.next();
        if all.next().is_some() {
            return Err(Duplicate);
        }
        // Obsolete non-ASCII values are allowed on the line, but aren't any of our ASCII directives.
        Ok(first.map(|v| std::str::from_utf8(v.as_bytes()).unwrap_or("\u{fffd}")))
    }
}

pub(crate) struct Duplicate;

pub(crate) async fn serve(listener: TcpListener, config: Arc<Config>, to_loop: mpsc::Sender<ToLoop>) {
    transport::accept(
        listener,
        |stream, peer| line(stream, peer.ip(), Arc::clone(&config), to_loop.clone()),
        |error| {
            sys::report(format_args!("velody-stage: accept failed: {error}; going on"));
        },
    )
    .await;
}

async fn line(stream: TcpStream, peer: IpAddr, config: Arc<Config>, to_loop: mpsc::Sender<ToLoop>) {
    let mut stream = BufReader::new(stream);
    let Ok(Ok((target, head))) = timeout(HEAD_TIMEOUT, read_head(&mut stream)).await else {
        return;
    };
    // The opening handshake doesn't accept early data: an HTTP body, pipelined
    // head or frame already received alongside the request closes the line.
    if !stream.buffer().is_empty() {
        return;
    }
    let (read, write) = stream.into_inner().into_split();
    let read = Arc::new(read);
    // Hyper owns header parsing and response framing. The director splits the
    // original URL bytes without requiring percent-encoded filenames.
    let io = tokio::io::join(Cursor::new(head).chain(Reader(Arc::clone(&read))), Writer { write, idle: None });
    let target = Arc::<[u8]>::from(target);
    let service = service_fn(move |request: Request<Incoming>| {
        let read = Arc::clone(&read);
        let config = Arc::clone(&config);
        let target = Arc::clone(&target);
        let to_loop = to_loop.clone();
        async move {
            if request.method() != Method::GET
                || request.headers().contains_key(CONTENT_LENGTH)
                || request.headers().contains_key(TRANSFER_ENCODING)
            {
                return Err(io::Error::other("unsupported request"));
            }
            let (parts, _) = request.into_parts();
            let call = Arc::new(Call { target, peer, headers: parts.headers });
            tokio::select! {
                biased;
                _ = disconnected(&read) => Err(io::Error::other("request disconnected")),
                answer = serve::answer(config, to_loop, call, parts.extensions) => answer,
            }
        }
    });
    // A caller who goes away in the middle is no fault of ours.
    drop(
        transport::builder(HEAD_TIMEOUT, MAX_LINE.saturating_mul(MAX_HEADERS.saturating_add(2)))
            .max_headers(MAX_HEADERS)
            .serve_connection(transport::io(io), service)
            .with_upgrades()
            .await,
    );
}

async fn disconnected(read: &OwnedReadHalf) {
    // A FIN before the answer is allowed to close the line. If more data
    // arrives separately, leave it alone; Hyper still serves only one request.
    if read.as_ref().peek(&mut [0]).await.is_ok_and(|n| n != 0) {
        std::future::pending::<()>().await;
    }
}

struct Reader(Arc<OwnedReadHalf>);

impl AsyncRead for Reader {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, dst: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let tcp = self.0.as_ref().as_ref();
        loop {
            ready!(tcp.poll_read_ready(cx))?;
            match tcp.try_read(dst.initialize_unfilled()) {
                Ok(n) => {
                    dst.advance(n);
                    return Poll::Ready(Ok(()));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Poll::Ready(Err(error)),
            }
        }
    }
}

struct Writer {
    write: OwnedWriteHalf,
    idle: Option<Pin<Box<Sleep>>>,
}

impl AsyncWrite for Writer {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, src: &[u8]) -> Poll<io::Result<usize>> {
        match Pin::new(&mut self.write).poll_write(cx, src) {
            Poll::Pending => {
                let idle = self.idle.get_or_insert_with(|| Box::pin(sleep(WRITE_IDLE)));
                ready!(idle.as_mut().poll(cx));
                Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
            }
            written @ Poll::Ready(_) => {
                self.idle = None;
                written
            }
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.write).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.write).poll_shutdown(cx)
    }
}

async fn read_head(stream: &mut BufReader<TcpStream>) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let mut line = Vec::new();
    read_line(stream, &mut line).await?;
    let target = line
        .strip_prefix(b"GET ")
        .and_then(|line| line.strip_suffix(b" HTTP/1.1\r\n"))
        .filter(|path| !path.contains(&b' '))
        .ok_or_else(broken)?
        .to_vec();
    let mut head = b"GET / HTTP/1.1\r\n".to_vec();
    for _ in 0..=MAX_HEADERS {
        read_line(stream, &mut line).await?;
        head.extend_from_slice(&line);
        if line == b"\r\n" {
            return Ok((target, head));
        }
    }
    Err(broken())
}

async fn read_line(stream: &mut BufReader<TcpStream>, line: &mut Vec<u8>) -> io::Result<()> {
    line.clear();
    stream.take(MAX_LINE as u64).read_until(b'\n', line).await?;
    if line.ends_with(b"\r\n") { Ok(()) } else { Err(broken()) }
}

fn broken() -> io::Error {
    io::Error::other("invalid request head")
}

pub(crate) fn full(bytes: impl Into<Bytes>) -> Body {
    Full::new(bytes.into()).map_err(|never| match never {}).boxed()
}

pub(crate) struct Head {
    response: Response<()>,
}

impl Head {
    pub(crate) fn new(code: StatusCode) -> Self {
        let mut response = Response::new(());
        *response.status_mut() = code;
        Self { response }
    }

    pub(crate) fn status(&mut self, status: StatusCode) {
        *self.response.status_mut() = status;
    }

    pub(crate) fn static_field(&mut self, name: HeaderName, value: &'static str) {
        self.response.headers_mut().insert(name, HeaderValue::from_static(value));
    }

    pub(crate) fn field(&mut self, name: HeaderName, value: &str) -> io::Result<()> {
        let mut parsed = HeaderValue::from_str(value).map_err(|_value| io::Error::other("invalid response header"))?;
        if matches!(name.as_str(), "set-cookie" | "location") {
            parsed.set_sensitive(true);
        }
        self.response.headers_mut().insert(name, parsed);
        Ok(())
    }

    pub(crate) fn finish(self, body: Body) -> Answer {
        Ok(self.response.map(|()| body))
    }
}

pub(crate) fn text_head(code: StatusCode, size: usize) -> io::Result<Head> {
    let mut head = Head::new(code);
    head.field(CONTENT_LENGTH, &size.to_string())?;
    head.static_field(CONTENT_TYPE, "text/plain; charset=utf-8");
    Ok(head)
}

pub(crate) fn text(code: StatusCode, body: &'static str) -> Answer {
    text_head(code, body.len())?.finish(full(body))
}

pub(crate) fn forbidden() -> Answer {
    text(StatusCode::FORBIDDEN, "forbidden\n")
}
pub(crate) fn missing() -> Answer {
    text(StatusCode::NOT_FOUND, "not found\n")
}
pub(crate) fn internal() -> Answer {
    text(StatusCode::INTERNAL_SERVER_ERROR, "Failed to open a WebSocket connection.\nSee server log for more information.\n")
}
