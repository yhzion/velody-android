//! Hyper reads the requests: at most 10 s for a head, one answer, then the line closes.
//! If a handler cannot answer, it returns an error and closes the line, as today's exception does.

use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Bytes, Incoming};
use hyper::header::{CONTENT_TYPE, RANGE};
use hyper::http::{Method, Request, Response, StatusCode};
use hyper::service::service_fn;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use velody_logic::line as transport;

use crate::{Log, health, log_line, media};

pub(crate) const NOT_FOUND: &[u8] = b"{\"ok\": false, \"error\": \"not found\"}";
const NOT_IMPLEMENTED: &[u8] = b"not implemented\n";
const JSON: &str = "application/json; charset=utf-8";
const IDLE: Duration = Duration::from_secs(10);
const BODY_MAX: u64 = 1024 * 1024;

pub(crate) type Answer = BoxBody<Bytes, io::Error>;

pub(crate) async fn serve(listener: TcpListener, config: Arc<health::Config>, log: Log) {
    transport::accept(
        listener,
        |stream, _| line(stream, Arc::clone(&config)),
        |error| {
            log_line(&log, true, format!("velody-bridge: accept failed: {error}; going on"));
        },
    )
    .await;
}

/// One caller, one request head of at most 64 KiB. A caller who half-closes can still read its answer.
async fn line(stream: TcpStream, config: Arc<health::Config>) {
    let request_line = Arc::new(RequestLine::default());
    let seen = Seen { stream, request_line: Arc::clone(&request_line) };
    let service = service_fn(move |request| answer(request, Arc::clone(&config), Arc::clone(&request_line)));
    // A caller who goes away in the middle is no fault of ours.
    drop(transport::builder(IDLE, 64 * 1024).serve_connection(transport::io(seen), service).await);
}

/// Keep today's GET and POST routes and 501 for other methods. A GET is routed on its whole target as the caller wrote it, because today's
/// `do_GET` compares `self.path`: a `#fragment` is part of the target, and leading slashes count as one, as CPython does (`gh-87389`).
async fn answer(
    request: Request<Incoming>,
    config: Arc<health::Config>,
    request_line: Arc<RequestLine>,
) -> Result<Response<Answer>, io::Error> {
    let (parts, body) = request.into_parts();
    if parts.method == Method::POST {
        // Today reads the body only when `Content-Length` says 0 < n <= 1 MiB, and answers after it: never more, never before.
        if body.size_hint().exact().is_some_and(|size| (1..=BODY_MAX).contains(&size)) {
            drop(body.collect().await);
        }
    } else if parts.method == Method::GET {
        let path = request_line.target();
        if path == "/health" {
            let Some(text) = health::body(&config).await else { return Err(io::Error::other("the line closes")) };
            return head(StatusCode::OK, JSON, full(text.as_bytes()));
        }
        if let Some(rest) = path.strip_prefix("/media/") {
            return media::send(rest, parts.headers.get(RANGE).map(|value| value.as_bytes()), &config.music).await;
        }
    } else if parts.method != Method::GET {
        return head(StatusCode::NOT_IMPLEMENTED, "text/plain; charset=utf-8", full(NOT_IMPLEMENTED));
    }
    head(StatusCode::NOT_FOUND, JSON, full(NOT_FOUND))
}

/// The request line as the caller wrote it, kept by the reader under hyper and read by the handler: hyper's URI drops the `#fragment`.
#[derive(Default)]
struct RequestLine(Mutex<Vec<u8>>);

impl RequestLine {
    /// Keep what came up to the end of the first line, which is never longer than the 64 KiB head.
    fn record(&self, bytes: &[u8]) {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !kept.contains(&b'\n') {
            kept.extend_from_slice(bytes.split_inclusive(|byte| *byte == b'\n').next().unwrap_or_default());
        }
    }

    /// The second word, the target: two or more leading slashes count as one, as in CPython's `parse_request` before `do_GET` reads it.
    fn target(&self) -> String {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let word = kept.split(u8::is_ascii_whitespace).nth(1).unwrap_or_default();
        let word = String::from_utf8_lossy(word);
        if word.starts_with("//") { format!("/{}", word.trim_start_matches('/')) } else { word.into_owned() }
    }
}

/// Hyper's reader: the stream, with the request line copied out of what hyper reads.
struct Seen {
    stream: TcpStream,
    request_line: Arc<RequestLine>,
}

impl AsyncRead for Seen {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let seen = self.get_mut();
        let previous = buf.filled().len();
        let read = Pin::new(&mut seen.stream).poll_read(cx, buf);
        if matches!(read, Poll::Ready(Ok(()))) {
            seen.request_line.record(buf.filled().get(previous..).unwrap_or_default());
        }
        read
    }
}

impl AsyncWrite for Seen {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().stream).poll_write(cx, buf)
    }

    fn poll_write_vectored(self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[io::IoSlice<'_>]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().stream).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_shutdown(cx)
    }
}

pub(crate) fn full(body: &[u8]) -> Answer {
    Full::new(Bytes::copy_from_slice(body)).map_err(|never| match never {}).boxed()
}

/// The status and the type of the body; `line` closes the line after it.
pub(crate) fn head(code: StatusCode, kind: &'static str, body: Answer) -> io::Result<Response<Answer>> {
    Response::builder().status(code).header(CONTENT_TYPE, kind).body(body).map_err(io::Error::other)
}

#[cfg(test)]
mod guard_request_head {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::timeout;

    async fn status_with_header(value_len: usize) -> Option<u16> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.expect("bind loopback fixture");
        let address = listener.local_addr().expect("fixture address");
        let config = Arc::new(health::Config::from_env());
        let serve_one = async {
            let (stream, _) = listener.accept().await.expect("accept fixture connection");
            line(stream, config).await;
        };
        let request = async {
            let mut stream = TcpStream::connect(address).await.expect("connect to fixture");
            let padding = "x".repeat(value_len);
            let head = format!("GET /unmatched HTTP/1.1\r\nHost: localhost\r\nX-Padding: {padding}\r\n\r\n");
            // An oversized head may be rejected before the write side finishes.
            drop(stream.write_all(head.as_bytes()).await);
            let mut response = Vec::new();
            drop(stream.read_to_end(&mut response).await);
            let status = std::str::from_utf8(&response).ok()?.lines().next()?;
            status.split_ascii_whitespace().nth(1)?.parse().ok()
        };
        let (_, status) = timeout(Duration::from_secs(2), async { tokio::join!(serve_one, request) }).await.ok()?;
        status
    }

    #[tokio::test]
    async fn oversized_headers_are_refused_before_routing() {
        let statuses = (status_with_header(63 * 1024).await, status_with_header(70 * 1024).await);
        assert_eq!(statuses, (Some(404), Some(431)), "oversized request headers must be refused before routing");
    }
}

#[cfg(test)]
mod guard_target {
    use super::*;
    use std::path::PathBuf;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::timeout;

    /// The status of the answer to one GET, asked again when the line closed: another test may hold every disk slot for a moment.
    async fn status(address: std::net::SocketAddr, target: &str) -> Option<u16> {
        for _ in 0..4 {
            let mut stream = TcpStream::connect(address).await.expect("connect to the fixture");
            stream.write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes()).await.expect("ask the fixture");
            let mut response = Vec::new();
            drop(stream.read_to_end(&mut response).await);
            let first = std::str::from_utf8(&response).ok().and_then(|text| text.lines().next());
            if let Some(code) = first.and_then(|first| first.split_ascii_whitespace().nth(1)).and_then(|code| code.parse().ok()) {
                return Some(code);
            }
        }
        None
    }

    /// A target is routed as the whole target says, as today's `do_GET` reads `self.path`: a fragment is part of it, slashes fold.
    #[tokio::test]
    async fn a_target_is_routed_as_the_whole_target_says() {
        let cache = crate::media::disk_fixture::Cache::new(&[("AbCdEfGh1234.m4a", b"0123456789")]);
        // Nothing outside this test is asked: no rex, no model file, no dependency.
        let mut config = health::Config::from_env();
        config.rex = PathBuf::new();
        config.models = PathBuf::new();
        config.music = cache.path().to_owned();
        for address in [&mut config.llm, &mut config.voice, &mut config.tts, &mut config.haru, &mut config.gateway] {
            address.clear();
        }
        let config = Arc::new(config);
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.expect("bind the fixture");
        let address = listener.local_addr().expect("fixture address");
        let served = Arc::clone(&config);
        let serving = velody_logic::sys::task(async move {
            while let Ok((stream, _)) = listener.accept().await {
                line(stream, Arc::clone(&served)).await;
            }
        });
        let routes = [
            ("/health", 200),
            ("//health", 200),
            ("health", 404),
            ("/health#frag", 404),
            ("/health#", 404),
            ("/health?x=1", 404),
            ("/HEALTH", 404),
            ("/health/", 404),
            ("/media/AbCdEfGh1234", 200),
            ("/media/AbCdEfGh1234.m4a", 200),
            ("/media/AbCdEfGh1234.m4a?v=1", 200),
            ("///media/AbCdEfGh1234.m4a", 200),
            ("/media/AbCdEfGh1234.m4a#frag", 200),
            ("/media/AbCdEfGh1234.m4a?v=1#frag", 200),
            ("/media/AbCdEfGh1234#frag", 404),
            ("/media/AbCdEfGh1234#frag.m4a", 404),
            ("http://127.0.0.1/media/AbCdEfGh1234.m4a", 404),
        ];
        let mut wrong = Vec::new();
        for (target, want) in routes {
            let got = timeout(Duration::from_secs(3), status(address, target)).await.ok().flatten();
            if got != Some(want) {
                wrong.push(format!("{target}: {got:?}, wanted {want}"));
            }
        }
        serving.abort();
        assert_eq!(wrong, Vec::<String>::new(), "a target is routed as the whole target says");
    }
}
