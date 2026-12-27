//! hyper reads the requests: a head waits at most 10 s, one answer, the line closed. What hyper refuses, it may refuse (decided 1);
//! what the service cannot take closes the line without an answer, as today's exception does.

use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Body;
use hyper::body::{Bytes, Incoming};
use hyper::header::{CONTENT_TYPE, RANGE};
use hyper::http::{Method, Request, Response, StatusCode};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, sleep};

use crate::{health, media};

pub const NOT_FOUND: &[u8] = b"{\"ok\": false, \"error\": \"not found\"}";
const NOT_IMPLEMENTED: &[u8] = b"not implemented\n";
const JSON: &str = "application/json; charset=utf-8";
const IDLE: Duration = Duration::from_secs(10);
const BODY_MAX: u64 = 1024 * 1024;
const ACCEPT_RETRY: Duration = Duration::from_millis(100);
const ACCEPT_LOG_EVERY: Duration = Duration::from_secs(1);

pub type Answer = BoxBody<Bytes, io::Error>;

pub async fn serve(listener: TcpListener, config: Arc<health::Config>) {
    let mut logged: Option<Instant> = None;
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(line(stream, Arc::clone(&config)));
            }
            Err(error) => {
                // A failed `accept` never ends the service, whatever systemd sees: a pause of 100 ms, a line at most a second, then on.
                if logged.is_none_or(|at| at.elapsed() >= ACCEPT_LOG_EVERY) {
                    eprintln!("velody-bridge: accept failed: {error}; going on");
                    logged = Some(Instant::now());
                }
                sleep(ACCEPT_RETRY).await;
            }
        }
    }
}

/// One caller: a head waits at most 10 s, a half-closed caller still gets its answer, the line closes after it.
async fn line(stream: TcpStream, config: Arc<health::Config>) {
    let service = service_fn(move |request| answer(request, Arc::clone(&config)));
    http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(IDLE)
        .keep_alive(false)
        .half_close(true)
        .auto_date_header(false)
        .serve_connection(TokioIo::new(stream), service)
        .await
        .ok();
}

/// The one place that turns a request into an answer: what today's `do_GET` and `do_POST` do, and 501 for any other method. Leading slashes
/// are one, as CPython takes them (`gh-87389`): `//health` is `/health`. An address in the target is the 404, as today.
async fn answer(request: Request<Incoming>, config: Arc<health::Config>) -> Result<Response<Answer>, io::Error> {
    let (parts, body) = request.into_parts();
    if parts.method == Method::POST {
        // Today reads the body only when `Content-Length` says 0 < n <= 1 MiB, and answers after it: never more, never before.
        if body.size_hint().exact().is_some_and(|size| (1..=BODY_MAX).contains(&size)) {
            body.collect().await.ok();
        }
    } else if parts.method == Method::GET && parts.uri.scheme().is_none() {
        let path = parts.uri.path_and_query().map_or("", |target| target.as_str()).trim_start_matches('/');
        if path == "health" {
            let Some(text) = health::body(&config).await else { return Err(io::Error::other("the line closes")) };
            return head(StatusCode::OK, JSON, full(text.as_bytes()));
        }
        if let Some(rest) = path.strip_prefix("media/") {
            return media::send(rest, parts.headers.get(RANGE).map(|value| value.as_bytes()), &config.music).await;
        }
    } else if parts.method != Method::GET {
        return head(StatusCode::NOT_IMPLEMENTED, "text/plain; charset=utf-8", full(NOT_IMPLEMENTED));
    }
    head(StatusCode::NOT_FOUND, JSON, full(NOT_FOUND))
}

pub fn full(body: &[u8]) -> Answer {
    Full::new(Bytes::copy_from_slice(body)).map_err(|never| match never {}).boxed()
}

/// The status, the type of the body, the line closed.
pub fn head(code: StatusCode, kind: &'static str, body: Answer) -> io::Result<Response<Answer>> {
    Response::builder().status(code).header(CONTENT_TYPE, kind).body(body).map_err(io::Error::other)
}
