//! One HTTP/1 request per loopback connection. Neither the requests nor the models' diagnostics go to a log.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Body, Bytes, Incoming};
use hyper::header::{CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, TRANSFER_ENCODING};
use hyper::{Method, Request, Response, StatusCode};
use serde::de::{Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, mpsc, oneshot};
use velody_logic::py::num;
use velody_logic::{line, sys};

use super::{Error, Models, SOUNDS};

const BODY_MAX: u64 = 16_000_000;
const HEAD_PATIENCE: Duration = Duration::from_secs(10);
const BODY_PATIENCE: Duration = Duration::from_secs(60);
const WAITING: usize = 8;
const CONNECTIONS: usize = 64;

// At most 3 MiB of floats and 4 MiB of base64, even for a list of empty strings.
const WIDTH: usize = 768;
const MAX_TEXTS: usize = 1024;
const MAX_TEXT_BYTES: usize = 64 * 1024;
const ROW_BYTES: usize = size_of::<[f32; WIDTH]>();

#[derive(PartialEq, Eq)]
struct Failure(StatusCode, &'static str);

const BAD_SIZE: Failure = Failure(StatusCode::BAD_REQUEST, "invalid body size");
const BAD_MEAN: Failure = Failure(StatusCode::BAD_REQUEST, "invalid mean request");
const BUSY: Failure = Failure(StatusCode::SERVICE_UNAVAILABLE, "service busy");
const NO_ROOM: Failure = Failure(StatusCode::SERVICE_UNAVAILABLE, "no room on the card");
const MODEL: Failure = Failure(StatusCode::INTERNAL_SERVER_ERROR, "model failed");

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        match error {
            // Only fixed protocol messages may leave the worker. An exception can contain the caller's words.
            Error::Bad(message) => {
                let reason = match message.as_str() {
                    "too short" => "too short",
                    "buffer size must be a multiple of element size" => "buffer size must be a multiple of element size",
                    _ => "invalid input",
                };
                Self(StatusCode::BAD_REQUEST, reason)
            }
            Error::NoMemory => NO_ROOM,
            Error::Model => MODEL,
        }
    }
}

#[derive(Deserialize)]
struct Mean {
    #[serde(deserialize_with = "texts")]
    texts: Vec<String>,
    #[serde(default)]
    question: bool,
}

/// Stop while decoding, before a small body can turn into millions of Strings or an unbounded model output.
fn texts<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<String>, D::Error> {
    struct Texts;

    impl<'de> Visitor<'de> for Texts {
        type Value = Vec<String>;

        fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            out.write_str("a bounded list of strings")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut entries: A) -> Result<Self::Value, A::Error> {
            let mut texts = Vec::new();
            while let Some(text) = entries.next_element::<String>()? {
                if texts.len() >= MAX_TEXTS || text.len() > MAX_TEXT_BYTES {
                    return Err(A::Error::custom("text limit exceeded"));
                }
                texts.push(text);
            }
            Ok(texts)
        }
    }

    input.deserialize_seq(Texts)
}

fn mean(models: &mut impl Models, body: &[u8]) -> Result<Bytes, Failure> {
    // Serde also accepts a positional array for a struct; the wire format requires an object.
    let body = std::str::from_utf8(body).map_err(|_invalid| BAD_MEAN)?;
    if !body.trim_ascii_start().starts_with('{') {
        return Err(BAD_MEAN);
    }
    let Mean { texts, question } = serde_json::from_str(body).map_err(|_invalid| BAD_MEAN)?;
    if texts.is_empty() {
        return Ok(Bytes::from_static(br#"{"vectors": ""}"#));
    }
    let expected = texts.len().checked_mul(ROW_BYTES).ok_or(BAD_MEAN)?;
    let values = models.mean(&texts, question)?;
    if size_of_val(values.as_slice()) != expected {
        return Err(MODEL);
    }
    // A row is a multiple of three bytes. Append its base64 without padding or a second matrix-sized buffer.
    let length = base64::encoded_len(expected, true).and_then(|n| n.checked_add(br#"{"vectors": ""}"#.len())).ok_or(MODEL)?;
    let mut encoded = String::new();
    encoded.try_reserve_exact(length).map_err(|_full| BUSY)?;
    encoded.push_str(r#"{"vectors": ""#);
    let mut row = [0; ROW_BYTES];
    for vector in values.as_chunks::<WIDTH>().0 {
        for (value, bytes) in vector.iter().zip(row.as_chunks_mut::<{ size_of::<f32>() }>().0) {
            if !value.is_finite() {
                return Err(MODEL);
            }
            bytes.copy_from_slice(&value.to_le_bytes());
        }
        STANDARD.encode_string(row.as_slice(), &mut encoded);
    }
    encoded.push_str("\"}");
    Ok(encoded.into())
}

fn dumps(answer: &Value) -> Bytes {
    num::json_dumps(answer, true, false, false).into()
}

fn sound(models: &mut impl Models, body: &[u8]) -> Result<Bytes, Failure> {
    let shares = models.sound(body)?;
    if !shares.iter().all(|share| (0.0..=1.0).contains(share)) {
        return Err(MODEL);
    }
    let scores: Map<_, _> = SOUNDS.into_iter().zip(shares).map(|(key, share)| (key.to_owned(), Value::from(share))).collect();
    Ok(num::json_dumps_object(&scores).into())
}

enum Task {
    Mean,
    Sound,
}

struct Job {
    task: Task,
    body: Bytes,
    answer: oneshot::Sender<Result<Bytes, Failure>>,
}

/// One owner for both models, including decoding and encoding away from the event loop.
fn work(mut models: impl Models, mut queued: mpsc::Receiver<Job>) {
    while let Some(Job { task, body, answer }) = queued.blocking_recv() {
        if answer.is_closed() {
            continue;
        }
        let (result, path) = match task {
            Task::Mean => (mean(&mut models, &body), "/mean"),
            Task::Sound => (sound(&mut models, &body), "/sound"),
        };
        if matches!(result, Err(NO_ROOM)) {
            sys::report(format_args!("senses: no room on the card for {path}"));
        }
        drop(answer.send(result));
    }
}

/// Stop accepting, cancel the connections and wait for the last inference and model teardown.
pub(super) async fn serve(models: impl Models, listener: TcpListener, stop: impl Future<Output = ()>) -> io::Result<()> {
    if !listener.local_addr()?.ip().is_loopback() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "senses requires a loopback listener"));
    }
    let (jobs, queued) = mpsc::channel(WAITING);
    let mut worker = sys::blocking(move || work(models, queued));
    let sockets = Arc::new(Semaphore::new(CONNECTIONS));
    let result = tokio::select! {
        () = stop => Ok(()),
        _ended = &mut worker => return Err(io::Error::other("the senses worker ended")),
        () = line::accept(listener, |stream, peer| {
            let jobs = jobs.clone();
            let slot = Arc::clone(&sockets).try_acquire_owned();
            async move {
                if peer.ip().is_loopback() && let Ok(_held) = slot {
                    connection(stream, jobs).await;
                }
            }
        }, |_error| {}) => Err(io::Error::other("the listener ended")),
    };
    drop(jobs);
    worker.await.map_err(|_died| io::Error::other("the senses worker failed"))?;
    result
}

async fn connection(stream: impl AsyncRead + AsyncWrite + Unpin, jobs: mpsc::Sender<Job>) {
    let handler = hyper::service::service_fn(move |request: Request<Incoming>| {
        let jobs = jobs.clone();
        async move { handle(&jobs, request).await }
    });
    let serving = line::builder(HEAD_PATIENCE, 64 * 1024).serve_connection(line::io(stream), handler);
    // A peer not reading a large answer must eventually release its socket and response buffer.
    drop(tokio::time::timeout(Duration::from_secs(300), serving).await);
}

type BodyError = Box<dyn std::error::Error + Send + Sync>;

fn body_size(request: &Request<impl Body>) -> Result<usize, Failure> {
    let mut lengths = request.headers().get_all(CONTENT_LENGTH).iter();
    let length = lengths.next().and_then(|value| value.to_str().ok()).ok_or(BAD_SIZE)?.trim();
    if lengths.next().is_some() || request.headers().contains_key(TRANSFER_ENCODING) || !length.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BAD_SIZE);
    }
    let length: u64 = length.parse().map_err(|_invalid| BAD_SIZE)?;
    if length > BODY_MAX {
        return Err(Failure(StatusCode::PAYLOAD_TOO_LARGE, "body too large"));
    }
    if request.body().size_hint().exact() != Some(length) {
        return Err(BAD_SIZE);
    }
    usize::try_from(length).map_err(|_invalid| BAD_SIZE)
}

async fn read_body(body: impl Body<Data = Bytes, Error: Into<BodyError>> + Unpin, size: usize) -> Result<Bytes, Failure> {
    let mut body = Limited::new(body, size);
    // Do not retain a collection of frames: a caller can send a recording one byte at a time.
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let data = frame.map_err(|_read| BAD_SIZE)?.into_data().map_err(|_trailers| BAD_SIZE)?;
        if data.len() == size && body.is_end_stream() {
            return Ok(data);
        }
        if bytes.is_empty() {
            bytes.try_reserve_exact(size).map_err(|_full| BUSY)?;
        }
        bytes.extend_from_slice(&data);
    }
    if bytes.len() != size {
        return Err(BAD_SIZE);
    }
    Ok(bytes.into())
}

async fn submit(
    jobs: &mpsc::Sender<Job>,
    task: Task,
    request: Request<impl Body<Data = Bytes, Error: Into<BodyError>> + Unpin>,
) -> Result<Bytes, Failure> {
    let size = body_size(&request)?;
    if size == 0 {
        return Err(match task {
            Task::Sound => Failure(StatusCode::BAD_REQUEST, "too short"),
            Task::Mean => BAD_MEAN,
        });
    }
    // Reserve before reading. Uploads and queued bodies share the same bound, even if the caller goes away.
    let slot = jobs.try_reserve().map_err(|_unavailable| BUSY)?;
    let body = tokio::time::timeout(BODY_PATIENCE, read_body(request.into_body(), size))
        .await
        .map_err(|_elapsed| Failure(StatusCode::REQUEST_TIMEOUT, "request timed out"))??;
    let (answer, result) = oneshot::channel();
    slot.send(Job { task, body, answer });
    result.await.map_err(|_closed| BUSY)?
}

async fn handle(
    jobs: &mpsc::Sender<Job>,
    request: Request<impl Body<Data = Bytes, Error: Into<BodyError>> + Unpin>,
) -> Result<Response<Full<Bytes>>, hyper::http::Error> {
    let uri = request.uri();
    let path =
        if uri.scheme().is_none() && uri.authority().is_none() && uri.query().is_none() { uri.path().trim_start_matches('/') } else { "" };
    let result = match (request.method(), path) {
        (&Method::GET, "health") => Ok(dumps(&json!({"ok": !jobs.is_closed(), "sounds": SOUNDS}))),
        (&Method::POST, "mean") => submit(jobs, Task::Mean, request).await,
        (&Method::POST, "sound") => submit(jobs, Task::Sound, request).await,
        (&Method::GET | &Method::POST, _) => Err(Failure(StatusCode::NOT_FOUND, "")),
        _ => Err(Failure(StatusCode::NOT_IMPLEMENTED, "not implemented")),
    };
    let (status, body) = match result {
        Ok(body) => (StatusCode::OK, body),
        Err(Failure(StatusCode::NOT_FOUND, _)) => (StatusCode::NOT_FOUND, Bytes::from_static(b"{}")),
        Err(Failure(code, message)) => (code, dumps(&json!({"error": message}))),
    };
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json")
        .header(CONTENT_LENGTH, body.len())
        .header(CONNECTION, "close")
        .body(Full::new(body))
}

#[cfg(test)]
mod tests;
