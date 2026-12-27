use crate::auth::{NonceCache, authenticate, proof_hex};
use crate::db::{Database, DegradedReason};
use crate::store;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::State;
use axum::http::{HeaderValue, Method, Request, StatusCode, header};
use axum::response::Response;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use serde::Serialize;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio::time::Instant;

pub const MAX_HEADER_BYTES: usize = 8192;
pub const MAX_BODY_BYTES: usize = 16_384;
/// How long a request head may take to arrive, the idle time before it included.
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
/// After a signal the end waits this long for the connections that are open.
pub const DRAIN_BOUND: Duration = Duration::from_secs(10);
const BODY_LIMIT: Duration = Duration::from_secs(5);
/// Connections served at once. A connection that says nothing gives its place back after
/// `HEADER_TIMEOUT`, so a flood costs the gateway one such round per hundred.
const MAX_CONNECTIONS: usize = 100;
/// After a failed `accept`: the pause before the next try, and the least time between two
/// lines about it.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);
const ACCEPT_LOG_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct AppState {
    pub key: [u8; 32],
    pub port: u16,
    pub nonces: Arc<Mutex<NonceCache>>,
    pub stopping: Arc<AtomicBool>,
    pub db: Arc<Mutex<Database>>,
}

#[derive(Serialize)]
struct Error<'a> {
    error: &'a str,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    schema: u8,
    latest_seq: i64,
    unfinished: i64,
}

/// The one place an answer is built: JSON body, content type, proof. An answer without a
/// proof refused the request before its signature was good, and closes the connection.
fn answer(status: StatusCode, body: &impl Serialize, proof: Option<String>) -> Response {
    let mut response = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(body).expect("a small body serializes"),
        ))
        .expect("static answer builds");
    let headers = response.headers_mut();
    if proof.is_none() {
        headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    if let Some(proof) = proof
        && let Ok(value) = header::HeaderValue::from_str(&proof)
    {
        headers.insert(header::HeaderName::from_static("x-velody-proof"), value);
    }
    response
}

/// A refusal in the shape of design 9.2: status, error code, message.
struct Refusal(u16, &'static str, &'static str);

impl Refusal {
    fn answer(self, proof: Option<String>) -> Response {
        let error = Error {
            error: self.1,
            message: self.2,
            reason: None,
        };
        let status = StatusCode::from_u16(self.0).expect("a known status");
        answer(status, &error, proof)
    }
}

const HEADERS_TOO_LARGE: Refusal = Refusal(413, "headers_too_large", "header block too large");
const BODY_TIMEOUT: Refusal = Refusal(408, "body_timeout", "request body took too long");
const BODY_TOO_LARGE: Refusal = Refusal(413, "body_too_large", "request body too large");
const BAD_BODY: Refusal = Refusal(400, "bad_request", "request body is malformed");
const BAD_TOKEN: Refusal = Refusal(401, "bad_token", "invalid or missing signature");
const BAD_HOST: Refusal = Refusal(403, "bad_host", "unexpected host");
const BAD_ORIGIN: Refusal = Refusal(403, "bad_origin", "origin header is not allowed");
const STOPPING: Refusal = Refusal(503, "stopping", "service is stopping");
const BUSY: Refusal = Refusal(503, "busy", "database is busy");
const INTERNAL: Refusal = Refusal(500, "internal", "database could not be read");
const WRONG_METHOD: Refusal = Refusal(405, "method_not_allowed", "health accepts GET only");
const NOT_FOUND: Refusal = Refusal(404, "not_found", "no such operation");

fn degraded(reason: DegradedReason, proof: Option<String>) -> Response {
    let error = Error {
        error: "degraded",
        message: "database is unavailable",
        reason: Some(reason.as_str()),
    };
    answer(StatusCode::SERVICE_UNAVAILABLE, &error, proof)
}

enum BodyRead {
    Bytes(Bytes),
    TooLarge,
    Bad,
}

async fn read_body(mut body: Body) -> BodyRead {
    let mut out = Vec::new();
    loop {
        let frame = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await;
        match frame {
            None => return BodyRead::Bytes(out.into()),
            Some(Ok(frame)) => {
                if let Ok(data) = frame.into_data() {
                    out.extend_from_slice(&data);
                    if out.len() > MAX_BODY_BYTES {
                        return BodyRead::TooLarge;
                    }
                }
            }
            Some(Err(_)) => return BodyRead::Bad,
        }
    }
}

async fn handle(State(state): State<AppState>, req: Request<Body>) -> Response {
    let (parts, body) = req.into_parts();
    let header_bytes: usize = parts
        .headers
        .iter()
        .map(|(name, value)| name.as_str().len() + value.len() + 4)
        .sum();
    if header_bytes > MAX_HEADER_BYTES {
        return HEADERS_TOO_LARGE.answer(None);
    }
    let bytes = match tokio::time::timeout(BODY_LIMIT, read_body(body)).await {
        Ok(BodyRead::Bytes(bytes)) => bytes,
        Ok(BodyRead::TooLarge) => return BODY_TOO_LARGE.answer(None),
        Ok(BodyRead::Bad) => return BAD_BODY.answer(None),
        Err(_) => return BODY_TIMEOUT.answer(None),
    };
    if parts.uri.scheme().is_some() || parts.uri.authority().is_some() {
        return BAD_TOKEN.answer(None);
    }
    let target = parts.uri.to_string();
    let Some(nonce) = authenticate(
        &state.key,
        &state.nonces,
        parts.method.as_str(),
        &target,
        &parts.headers,
        &bytes,
    ) else {
        return BAD_TOKEN.answer(None);
    };
    let proof = Some(proof_hex(&state.key, &nonce));
    let mut hosts = parts.headers.get_all(header::HOST).iter();
    let port = state.port.to_string();
    let host_ok = hosts
        .next()
        .and_then(|value| value.to_str().ok())
        .is_some_and(|host| {
            ["127.0.0.1", "localhost"]
                .iter()
                .any(|name| host == format!("{name}:{port}"))
        })
        && hosts.next().is_none();
    if !host_ok {
        return BAD_HOST.answer(proof);
    }
    if parts.headers.contains_key(header::ORIGIN) {
        return BAD_ORIGIN.answer(proof);
    }
    if state.stopping.load(Ordering::SeqCst) {
        return STOPPING.answer(proof);
    }
    let db = state.db.lock().unwrap_or_else(PoisonError::into_inner);
    let conn = match &*db {
        Database::Ready(conn) => conn,
        Database::Degraded { reason, .. } => return degraded(*reason, proof),
    };
    if parts.uri.path() != "/v1/health" {
        return NOT_FOUND.answer(proof);
    }
    if parts.method != Method::GET {
        return WRONG_METHOD.answer(proof);
    }
    // Design 9.2, operation 11: the counters of the file itself.
    let counters = match store::counters(conn) {
        Ok(c) => c,
        Err(err) => {
            tracing::error!("health counters failed: {err}");
            return fault(&err, proof);
        }
    };
    let health = Health {
        status: "ok",
        schema: 1,
        latest_seq: counters.latest_seq,
        unfinished: counters.unfinished,
    };
    answer(StatusCode::OK, &health, proof)
}

/// 4.6 tells the faults apart: only a corrupt or a full database is degraded.
fn fault(err: &store::Error, proof: Option<String>) -> Response {
    match err {
        store::Error::Busy => BUSY.answer(proof),
        store::Error::DiskFull => degraded(DegradedReason::DiskFull, proof),
        store::Error::Corrupt(_) => degraded(DegradedReason::DatabaseCorrupt, proof),
        _ => INTERNAL.answer(proof),
    }
}

/// The accept loop of our own. A permit is taken before `accept`, so never more than
/// `MAX_CONNECTIONS` sockets are held; each connection is a task of the set, and finished
/// tasks are taken out here. After the signal connections are still accepted, so that an
/// authenticated call gets `503 stopping`, until the set is empty or `drain_bound` passed.
pub async fn serve(
    listener: TcpListener,
    state: AppState,
    shutdown: Arc<Notify>,
    header_timeout: Duration,
    drain_bound: Duration,
) {
    let app = axum::Router::new().fallback(handle).with_state(state);
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut set: JoinSet<()> = JoinSet::new();
    let mut permit = None::<OwnedSemaphorePermit>;
    let (mut deadline, mut next_log) = (None, None);
    loop {
        if deadline.is_some_and(|at| set.is_empty() || Instant::now() >= at) {
            break;
        }
        tokio::select! {
            biased;
            _ = shutdown.notified(), if deadline.is_none() => deadline = Some(Instant::now() + drain_bound),
            _ = set.join_next(), if !set.is_empty() => {}
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {}
            acquired = permits.clone().acquire_owned(), if permit.is_none() => permit = acquired.ok(),
            accepted = listener.accept(), if permit.is_some() => match accepted {
                Ok((stream, _)) => {
                    let permit = permit.take().expect("a permit was taken before accept");
                    let service = TowerToHyperService::new(app.clone());
                    set.spawn(async move {
                        let _permit = permit;
                        let _ = hyper::server::conn::http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(header_timeout)
                            .max_buf_size(32 * 1024)
                            .serve_connection(TokioIo::new(stream), service)
                            .await;
                    });
                }
                Err(err) => {
                    if next_log.is_none_or(|at| Instant::now() >= at) {
                        tracing::warn!("accept failed: {err}; trying again every {ACCEPT_RETRY:?}");
                        next_log = Some(Instant::now() + ACCEPT_LOG_EVERY);
                    }
                    tokio::time::sleep(ACCEPT_RETRY).await;
                }
            },
        }
    }
    set.abort_all();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    /// A database another program holds is busy, not corrupt.
    #[tokio::test]
    async fn a_busy_database_is_not_told_as_corrupt() {
        let path = std::env::temp_dir().join(format!("velody-queue-busy-{}", std::process::id()));
        let holder = Connection::open(&path).expect("holder");
        holder
            .execute_batch("CREATE TABLE IF NOT EXISTS meta (key, value); BEGIN EXCLUSIVE")
            .expect("exclusive lock");
        let reader = Connection::open(&path).expect("reader");
        reader.busy_timeout(Duration::ZERO).expect("no wait");
        let err = store::counters(&reader).expect_err("the lock is held");
        let response = fault(&err, None);
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .expect("body");
        let body: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(body["error"], "busy");
        assert!(body.get("reason").is_none());
        drop((holder, reader));
        let _ = std::fs::remove_file(path);
    }
}
