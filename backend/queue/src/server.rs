use crate::auth::{NonceCache, authenticate, credentials, proof_hex};
use crate::http::{self, Failure, limits};
use crate::sched::Runner;
use axum::body::Body;
use axum::http::{HeaderValue, Request, header};
use axum::response::{IntoResponse, Response};
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio::time::Instant;

/// How long a request head may take to arrive, the idle time before it included.
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
/// After a signal the end waits this long for the connections that are open.
pub const DRAIN_BOUND: Duration = Duration::from_secs(9);
/// After a failed `accept`: the pause before the next try, and the least time between two
/// lines about it.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);
const ACCEPT_LOG_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct AppState {
    pub key: [u8; 32],
    pub port: u16,
    pub nonces: Arc<Mutex<NonceCache>>,
    pub runner: Arc<Runner>,
}

impl AppState {
    pub(crate) fn wake(&self) {
        self.runner.wake();
    }
}

fn unsigned(error: Failure) -> Response {
    let mut response = error.into_response();
    response
        .headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));
    response
}

/// Outside the router: only transport limits and the signature see the raw request.
async fn handle(
    app: AppState,
    gate: Arc<AtomicBool>,
    permit: Arc<OwnedSemaphorePermit>,
    framing_ok: bool,
    req: Request<hyper::body::Incoming>,
) -> Response {
    let (parts, body) = req.into_parts();
    if let Err(error) = limits::headers(&parts.headers) {
        return unsigned(error);
    }
    let Some(credentials) = credentials(&parts.headers) else {
        return unsigned(limits::BAD_TOKEN);
    };
    if !framing_ok {
        return unsigned(limits::BAD_REQUEST);
    }
    let bytes = match limits::body(Body::new(body)).await {
        Ok(bytes) => bytes,
        Err(error) => return unsigned(error),
    };
    if parts.uri.scheme().is_some() || parts.uri.authority().is_some() {
        return unsigned(limits::BAD_TOKEN);
    }
    let Some(nonce) = authenticate(
        &app.key,
        &app.nonces,
        parts.method.as_str(),
        &parts.uri.to_string(),
        credentials,
        &bytes,
    ) else {
        return unsigned(limits::BAD_TOKEN);
    };
    let proof = proof_hex(&app.key, &nonce);
    let runner = Arc::clone(&app.runner);
    let mut hosts = parts.headers.get_all(header::HOST).iter();
    let host = hosts.next().and_then(|v| v.to_str().ok());
    let mut response = if hosts.next().is_some()
        || !["127.0.0.1", "localhost"]
            .into_iter()
            .any(|name| host == Some(format!("{name}:{}", app.port).as_str()))
    {
        Failure::new(403, "bad_host", "unexpected host").into_response()
    } else if parts.headers.contains_key(header::ORIGIN) {
        Failure::new(403, "bad_origin", "origin header is not allowed").into_response()
    } else {
        // Once started, SQLite work and its post-commit wake run together even if the
        // caller has hung up. A busy database does not park an async executor thread.
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            http::dispatch(&app, &gate, parts, bytes)
        })
        .await
        .unwrap_or_else(|_| {
            Failure::new(500, "internal", "the operation could not be completed").into_response()
        })
    };
    if runner.stopping() {
        response
            .headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    if let Ok(value) = HeaderValue::from_str(&proof) {
        response.headers_mut().insert("x-velody-proof", value);
    }
    response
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
    let gate = Arc::new(AtomicBool::new(false));
    let permits = Arc::new(Semaphore::new(limits::MAX_CONNECTIONS));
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
                    let permit = Arc::new(permit.take().expect("a permit was taken before accept"));
                    let (app, gate) = (state.clone(), Arc::clone(&gate));
                    let (stream, wire) = limits::wire::observe(stream);
                    let service = service_fn(move |req| {
                        let (app, gate) = (app.clone(), Arc::clone(&gate));
                        let (permit, ok) = (Arc::clone(&permit), wire.next());
                        async move { Ok::<_, Infallible>(handle(app, gate, permit, ok, req).await) }
                    });
                    set.spawn(async move {
                        let _ = hyper::server::conn::http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(header_timeout)
                            .max_buf_size(limits::wire::WIRE_HEAD)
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
    use axum::http::StatusCode;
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
        let err = crate::store::counters(&reader).expect_err("the lock is held");
        let response = http::storage_error(err).into_response();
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
