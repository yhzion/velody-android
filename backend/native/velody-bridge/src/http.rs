//! Hyper reads the requests: at most 10 s for a head, one answer, then the line closes.
//! If a handler cannot answer, it returns an error and closes the line, as today's exception does.

use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Bytes, Incoming};
use hyper::header::{CONTENT_TYPE, RANGE};
use hyper::http::{Method, Request, Response, StatusCode};
use hyper::service::service_fn;
use std::io;
use std::sync::Arc;
use std::time::Duration;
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
    let service = service_fn(move |request| answer(request, Arc::clone(&config)));
    // A caller who goes away in the middle is no fault of ours.
    drop(transport::builder(IDLE, 64 * 1024).serve_connection(transport::io(stream), service).await);
}

/// Keep today's GET and POST routes and 501 for other methods. A target with its own scheme gets the 404 on GET.
/// Treat leading slashes as one, as CPython does (`gh-87389`): `//health` is `/health`.
async fn answer(request: Request<Incoming>, config: Arc<health::Config>) -> Result<Response<Answer>, io::Error> {
    let (parts, body) = request.into_parts();
    if parts.method == Method::POST {
        // Today reads the body only when `Content-Length` says 0 < n <= 1 MiB, and answers after it: never more, never before.
        if body.size_hint().exact().is_some_and(|size| (1..=BODY_MAX).contains(&size)) {
            drop(body.collect().await);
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

pub(crate) fn full(body: &[u8]) -> Answer {
    Full::new(Bytes::copy_from_slice(body)).map_err(|never| match never {}).boxed()
}

/// The status, the type of the body, the line closed.
pub(crate) fn head(code: StatusCode, kind: &'static str, body: Answer) -> io::Result<Response<Answer>> {
    Response::builder().status(code).header(CONTENT_TYPE, kind).body(body).map_err(io::Error::other)
}
