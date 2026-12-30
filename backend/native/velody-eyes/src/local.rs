//! A service of this machine alone: one HTTP/1 request per loopback connection, answered one after the other by whoever owns the
//! models. Neither the requests nor the models' diagnostics go to a log.

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Body, Bytes, Incoming};
use hyper::header::{CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, TRANSFER_ENCODING};
use hyper::{Method, Request, Response, StatusCode};
use serde_json::{Value, json};
use std::io;
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, mpsc, oneshot};
use velody_logic::py::num;
use velody_logic::{line, sys};

const HEAD_PATIENCE: Duration = Duration::from_secs(10);
const BODY_PATIENCE: Duration = Duration::from_secs(60);
pub(crate) const WAITING: usize = 8;
const CONNECTIONS: usize = 64;

/// The status, and the words of the error; without words the answer is empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Failure(pub(crate) StatusCode, pub(crate) &'static str);

pub(crate) const BUSY: Failure = Failure(StatusCode::SERVICE_UNAVAILABLE, "service busy");
pub(crate) const NO_ROOM: Failure = Failure(StatusCode::SERVICE_UNAVAILABLE, "no room on the card");

/// Why a body is not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Size {
    /// None that is told, or another one than was sent.
    Strange,
    Empty,
    Large,
}

pub(crate) enum Route<T> {
    /// Known without a model.
    Told(Bytes),
    Ask(T),
}

pub(crate) trait Site: Send + 'static {
    /// What a request asks of the models, beside its body.
    type Task: Send + 'static;
    const NAME: &'static str;
    /// The longest body in bytes.
    const LONGEST: u64;
    /// What its answers are. An error has words only where they are JSON.
    const CONTENT: &'static str = "application/json";

    /// `alive`: the models still answer.
    fn route(method: &Method, path: &str, headers: &HeaderMap, alive: bool) -> Result<Route<Self::Task>, Failure>;
    fn unfit(task: &Self::Task, size: Size) -> Failure;
    fn answer(&mut self, task: &Self::Task, body: &[u8]) -> Result<Bytes, Failure>;
}

pub(crate) struct Job<T> {
    task: T,
    body: Bytes,
    answer: oneshot::Sender<Result<Bytes, Failure>>,
}

type Queue<T> = Arc<Mutex<mpsc::Receiver<Job<T>>>>;

/// Decoding and encoding are done here too, away from the event loop.
pub(crate) fn work<S: Site>(mut site: S, queued: &Queue<S::Task>) {
    let next = || queued.lock().unwrap_or_else(PoisonError::into_inner).blocking_recv();
    while let Some(Job { task, body, answer }) = next() {
        if answer.is_closed() {
            continue;
        }
        let result = site.answer(&task, &body);
        if result == Err(NO_ROOM) {
            sys::report(format_args!("{}: no room on the card", S::NAME));
        }
        drop(answer.send(result));
    }
}

/// On the first of the devices that has room. What was traced for a card lies in the folder of its name, what was for the processor
/// beside it.
pub(crate) fn somewhere<S>(name: &str, folder: &Path, devices: &str, load: impl Fn(&Path) -> Result<S, String>) -> Result<S, String> {
    let began = Instant::now();
    let on = |device: &str| match device {
        "cpu" => load(folder),
        card if card.strip_prefix("cuda:").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) => {
            load(&folder.join(card))
        }
        other => Err(format!("no such device: {other:?}")),
    };
    let mut rest = devices.split(',').peekable();
    loop {
        let device = rest.next().unwrap_or_default();
        match on(device) {
            Err(why) if rest.peek().is_some() => {
                sys::report(format_args!("{name}: not on {device}: {}", why.chars().take(160).collect::<String>()));
            }
            Ok(site) => {
                sys::report(format_args!("{name}: ready on {device} after {:.0} s", began.elapsed().as_secs_f64()));
                return Ok(site);
            }
            why => return why,
        }
    }
}

pub(crate) fn port(key: &str, or: u16) -> Result<u16, String> {
    sys::env_var(key).map_or(Ok(or), |port| port.parse().map_err(|why| format!("invalid {key}: {why}")))
}

/// Serves until a signal ends it. Each of the sites answers one request at a time.
pub(crate) fn run<S: Site>(sites: Vec<S>, port: u16) -> Result<(), String> {
    let executor = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|why| why.to_string())?;
    executor.block_on(async {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).map_err(|why| why.to_string())?;
        let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).map_err(|why| why.to_string())?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await.map_err(|why| why.to_string())?;
        let stop = async move {
            tokio::select! {
                _signal = term.recv() => (),
                _signal = interrupt.recv() => (),
            }
        };
        serve(sites, listener, stop).await.map_err(|why| why.to_string())
    })
}

/// Stop accepting, cancel the connections and wait for the last inference and model teardown.
pub(crate) async fn serve<S: Site>(sites: Vec<S>, listener: TcpListener, stop: impl Future<Output = ()>) -> io::Result<()> {
    if !listener.local_addr()?.ip().is_loopback() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "this service requires a loopback listener"));
    }
    let (jobs, queued) = mpsc::channel(WAITING);
    let queued = Arc::new(Mutex::new(queued));
    let mut workers = tokio::task::JoinSet::new();
    for site in sites {
        let queued = Arc::clone(&queued);
        let work = sys::blocking(move || work(site, &queued));
        workers.spawn(work);
    }
    drop(queued);
    let sockets = Arc::new(Semaphore::new(CONNECTIONS));
    let result = tokio::select! {
        () = stop => Ok(()),
        _ended = workers.join_next() => return Err(io::Error::other("the worker of the models ended")),
        () = line::accept(listener, |stream, peer| {
            let jobs = jobs.clone();
            let slot = Arc::clone(&sockets).try_acquire_owned();
            async move {
                if peer.ip().is_loopback() && let Ok(_held) = slot {
                    connection::<S>(stream, jobs).await;
                }
            }
        }, |_error| {}) => Err(io::Error::other("the listener ended")),
    };
    drop(jobs);
    while let Some(worker) = workers.join_next().await {
        worker.map_err(io::Error::other)?.map_err(|_died| io::Error::other("the worker of the models failed"))?;
    }
    result
}

pub(crate) async fn connection<S: Site>(stream: impl AsyncRead + AsyncWrite + Unpin, jobs: mpsc::Sender<Job<S::Task>>) {
    let handler = hyper::service::service_fn(move |request: Request<Incoming>| {
        let jobs = jobs.clone();
        async move { handle::<S>(&jobs, request).await }
    });
    let serving = line::builder(HEAD_PATIENCE, 64 * 1024).serve_connection(line::io(stream), handler);
    // A peer not reading a large answer must eventually release its socket and response buffer.
    drop(tokio::time::timeout(Duration::from_secs(300), serving).await);
}

type BodyError = Box<dyn std::error::Error + Send + Sync>;

fn body_size(request: &Request<impl Body>, longest: u64) -> Result<usize, Size> {
    let mut lengths = request.headers().get_all(CONTENT_LENGTH).iter();
    let length = lengths.next().and_then(|value| value.to_str().ok()).ok_or(Size::Strange)?.trim();
    if lengths.next().is_some() || request.headers().contains_key(TRANSFER_ENCODING) || !length.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Size::Strange);
    }
    let length: u64 = length.parse().map_err(|_invalid| Size::Strange)?;
    if length > longest {
        return Err(Size::Large);
    }
    if request.body().size_hint().exact() != Some(length) {
        return Err(Size::Strange);
    }
    let length = usize::try_from(length).map_err(|_invalid| Size::Strange)?;
    if length == 0 { Err(Size::Empty) } else { Ok(length) }
}

/// Nothing told: there is no room for it.
async fn read_body(body: impl Body<Data = Bytes, Error: Into<BodyError>> + Unpin, size: usize) -> Result<Bytes, Option<Size>> {
    let mut body = Limited::new(body, size);
    // Do not retain a collection of frames: a caller can send a recording one byte at a time.
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let data = frame.map_err(|_read| Some(Size::Strange))?.into_data().map_err(|_trailers| Some(Size::Strange))?;
        if data.len() == size && body.is_end_stream() {
            return Ok(data);
        }
        if bytes.is_empty() {
            bytes.try_reserve_exact(size).map_err(|_full| None)?;
        }
        bytes.extend_from_slice(&data);
    }
    if bytes.len() != size {
        return Err(Some(Size::Strange));
    }
    Ok(bytes.into())
}

async fn submit<S: Site>(
    jobs: &mpsc::Sender<Job<S::Task>>,
    task: S::Task,
    request: Request<impl Body<Data = Bytes, Error: Into<BodyError>> + Unpin>,
) -> Result<Bytes, Failure> {
    let size = body_size(&request, S::LONGEST).map_err(|size| S::unfit(&task, size))?;
    // Reserve before reading. Uploads and queued bodies share the same bound, even if the caller goes away.
    let slot = jobs.try_reserve().map_err(|_unavailable| BUSY)?;
    let body = tokio::time::timeout(BODY_PATIENCE, read_body(request.into_body(), size))
        .await
        .map_err(|_elapsed| Failure(StatusCode::REQUEST_TIMEOUT, "request timed out"))?
        .map_err(|size| size.map_or(BUSY, |size| S::unfit(&task, size)))?;
    let (answer, result) = oneshot::channel();
    slot.send(Job { task, body, answer });
    result.await.map_err(|_closed| BUSY)?
}

pub(crate) fn dumps(answer: &Value) -> Bytes {
    num::json_dumps(answer, true, false, false).into()
}

pub(crate) async fn handle<S: Site>(
    jobs: &mpsc::Sender<Job<S::Task>>,
    request: Request<impl Body<Data = Bytes, Error: Into<BodyError>> + Unpin>,
) -> Result<Response<Full<Bytes>>, hyper::http::Error> {
    let uri = request.uri();
    let path = if uri.scheme().is_none() && uri.authority().is_none() && uri.query().is_none() { uri.path() } else { "" };
    let result = match S::route(request.method(), path, request.headers(), !jobs.is_closed()) {
        Ok(Route::Told(body)) => Ok(body),
        Ok(Route::Ask(task)) => submit::<S>(jobs, task, request).await,
        Err(failure) => Err(failure),
    };
    let (status, body) = match result {
        Ok(body) => (StatusCode::OK, body),
        Err(Failure(status, _)) if S::CONTENT != "application/json" => (status, Bytes::new()),
        Err(Failure(status, "")) => (status, Bytes::from_static(b"{}")),
        Err(Failure(status, message)) => (status, dumps(&json!({"error": message}))),
    };
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, S::CONTENT)
        .header(CONTENT_LENGTH, body.len())
        .header(CONNECTION, "close")
        .body(Full::new(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_device_says_why_and_no_name_leaves_the_folder() {
        let on = |devices: &str| somewhere("models", Path::new("/missing"), devices, |folder| Err::<(), _>(folder.display().to_string()));
        for devices in ["", "not-a-cpu", "cpu,cuda:../x", "cuda:0,cuda:", "cpu,cuda"] {
            assert!(matches!(on(devices), Err(why) if why.contains("no such device")), "{devices}");
        }
        assert_eq!(on("cuda:0,cpu"), Err("/missing".to_owned()));
        assert_eq!(on("cpu,cuda:12"), Err("/missing/cuda:12".to_owned()));
    }
}
