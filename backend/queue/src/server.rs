use crate::auth::{NonceCache, VerifiedNonce, authenticate, credentials, proof_hex};
use crate::http::{self, Failure, limits};
use crate::sched::Runner;
use axum::body::{Body, Bytes, to_bytes};
use axum::http::{HeaderValue, Request, StatusCode, header, request::Parts};
use axum::response::{IntoResponse, Response};
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant as StopInstant};
use tokio::net::TcpListener;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio::time::Instant;

/// One budget for the first request, before a signature can be verified.
pub const PRE_AUTH_WAIT: Duration = Duration::from_millis(1500);
const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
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

/// The signature is checked before this. A nonce is spent only by a request that is
/// handled: one refused because the service stops leaves it for the retry.
fn admit(app: &AppState, nonce: &VerifiedNonce) -> Result<(), AdmissionRefusal> {
    let mut cache = app
        .nonces
        .lock()
        .map_err(|_poisoned| AdmissionRefusal::BadToken)?;
    if nonce.spent(&mut cache) {
        return Err(AdmissionRefusal::BadToken);
    }
    if app.runner.stopping() {
        return Err(AdmissionRefusal::Stopping);
    }
    if !nonce.admit(&mut cache) {
        return Err(AdmissionRefusal::BadToken);
    }
    Ok(())
}

enum AdmissionRefusal {
    BadToken,
    Stopping,
}

// The service can stop between admission and the database gate of dispatch; a request
// refused there was not handled either.
async fn release_if_stopping(app: &AppState, nonce: &VerifiedNonce, reply: Response) -> Response {
    if reply.status() != StatusCode::SERVICE_UNAVAILABLE {
        return reply;
    }
    let (parts, body) = reply.into_parts();
    // A 503 is a short JSON error, never a stream.
    let Ok(bytes) = to_bytes(body, usize::MAX).await else {
        return http::INTERNAL.into_response();
    };
    let stopping = serde_json::from_slice::<serde_json::Value>(&bytes).is_ok_and(|body| {
        body.get("error").and_then(serde_json::Value::as_str) == Some("stopping")
    });
    if stopping && let Ok(mut cache) = app.nonces.lock() {
        nonce.release(&mut cache);
    }
    Response::from_parts(parts, Body::from(bytes))
}

/// Outside the router: only transport limits and the signature see the raw request.
async fn handle(
    app: AppState,
    permit: Arc<OwnedSemaphorePermit>,
    first_deadline: Option<Instant>,
    req: Request<hyper::body::Incoming>,
) -> Response {
    let (parts, body) = req.into_parts();
    let target = parts.uri.to_string();
    if let Err(error) = limits::headers(&parts, &target) {
        return unsigned(error);
    }
    let Some(credentials) = credentials(&parts.headers) else {
        return unsigned(limits::BAD_TOKEN);
    };
    let bytes = match limits::body(Body::new(body), first_deadline).await {
        Ok(bytes) => bytes,
        Err(error) => return unsigned(error),
    };
    if parts.uri.scheme().is_some() || parts.uri.authority().is_some() {
        return unsigned(limits::BAD_TOKEN);
    }
    let Some((nonce_text, nonce)) = authenticate(
        &app.key,
        parts.method.as_str(),
        &target,
        credentials,
        &bytes,
    ) else {
        return unsigned(limits::BAD_TOKEN);
    };
    match admit(&app, &nonce) {
        Ok(()) => {
            let proof = proof_hex(&app.key, nonce_text);
            let response = dispatch(&app, permit, parts, bytes).await;
            with_proof(release_if_stopping(&app, &nonce, response).await, &proof)
        }
        Err(AdmissionRefusal::BadToken) => unsigned(limits::BAD_TOKEN),
        Err(AdmissionRefusal::Stopping) => {
            let proof = proof_hex(&app.key, nonce_text);
            let error = http::storage_error(crate::store::Error::Refused("stopping"));
            with_proof(unsigned(error), &proof)
        }
    }
}

async fn dispatch(
    app: &AppState,
    permit: Arc<OwnedSemaphorePermit>,
    parts: Parts,
    bytes: Bytes,
) -> Response {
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
        let app = app.clone();
        crate::sys::blocking(move || {
            let _permit = permit;
            http::dispatch(&app, parts, bytes)
        })
        .await
        .unwrap_or_else(|_| http::INTERNAL.into_response())
    };
    if app.runner.stopping() {
        response
            .headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    response
}

fn with_proof(mut response: Response, proof: &str) -> Response {
    if let Ok(value) = HeaderValue::from_str(proof) {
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
    pre_auth_wait: Duration,
    drain_bound: Duration,
) {
    let stopped = async {
        shutdown.notified().await;
        let now = StopInstant::now();
        now.checked_add(crate::sched::SHUTDOWN_BOUND).unwrap_or(now)
    };
    serve_until(listener, state, stopped, pre_auth_wait, drain_bound).await;
}

/// Drain after the stop signal, returning its original deadline to the caller.
#[expect(
    clippy::significant_drop_tightening,
    reason = "the accept permit is reused each turn and moved into the connection task"
)]
pub async fn serve_until(
    listener: TcpListener,
    state: AppState,
    stopped: impl Future<Output = StopInstant>,
    pre_auth_wait: Duration,
    drain_bound: Duration,
) -> StopInstant {
    tokio::pin!(stopped);
    let permits = Arc::new(Semaphore::new(limits::MAX_CONNECTIONS));
    let mut set: JoinSet<()> = JoinSet::new();
    let mut permit = None::<OwnedSemaphorePermit>;
    let (mut deadline, mut next_log) = (None, None);
    let end;
    let mut retry_at = None;
    loop {
        if let Some((at, stop_at)) = deadline
            && (set.is_empty() || Instant::now() >= at)
        {
            end = stop_at;
            break;
        }
        tokio::select! {
            biased;
            stop_at = &mut stopped, if deadline.is_none() => {
                state.runner.begin_stop();
                let now = Instant::now();
                let drain = now.checked_add(drain_bound).unwrap_or(now);
                deadline = Some((drain.min(Instant::from_std(stop_at)), stop_at));
            }
            _ = set.join_next(), if !set.is_empty() => {}
            _ = tokio::time::sleep_until(deadline.map_or_else(Instant::now, |(at, _)| at)), if deadline.is_some() => {}
            _ = tokio::time::sleep_until(retry_at.unwrap_or_else(Instant::now)), if retry_at.is_some() => retry_at = None,
            acquired = permits.clone().acquire_owned(), if permit.is_none() => permit = acquired.ok(),
            accepted = listener.accept(), if permit.is_some() && retry_at.is_none() => match accepted {
                Ok((stream, _)) => {
                    let Some(taken) = permit.take() else { continue };
                    let permit = Arc::new(taken);
                    let app = state.clone();
                    let until = Instant::now()
                        .checked_add(pre_auth_wait)
                        .unwrap_or_else(Instant::now);
                    set.spawn(async move {
                        let first_head = AtomicBool::new(false);
                        let service = service_fn(|req| {
                            let first = !first_head.swap(true, Ordering::Relaxed);
                            let call = handle(app.clone(), Arc::clone(&permit), first.then_some(until), req);
                            async { Ok::<_, Infallible>(call.await) }
                        });
                        let conn = hyper::server::conn::http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(HEADER_TIMEOUT)
                            // Let the application return its size error for a parsed 8 KiB head.
                            .max_buf_size(32 * 1024)
                            // Every header is at least 4 bytes: only the size of the head decides, not hyper's 100 headers.
                            .max_headers(2048)
                            .serve_connection(TokioIo::new(limits::wire::Wire::new(stream)), service);
                        tokio::pin!(conn);
                        tokio::select! {
                            biased;
                            _ = tokio::time::sleep_until(until) => {
                                // Once parsed, the first body uses the same deadline. Later
                                // requests only get here on an authenticated connection.
                                if first_head.load(Ordering::Relaxed)
                                    && let Err(error) = conn.await
                                {
                                    tracing::debug!("connection after first deadline: {error}");
                                }
                            }
                            _ = &mut conn => {}
                        }
                    });
                }
                Err(err) => {
                    if next_log.is_none_or(|at| Instant::now() >= at) {
                        tracing::warn!("accept failed: {err}; trying again every {ACCEPT_RETRY:?}");
                        next_log = Some(
                            Instant::now()
                                .checked_add(ACCEPT_LOG_EVERY)
                                .unwrap_or_else(Instant::now),
                        );
                    }
                    retry_at = Instant::now().checked_add(ACCEPT_RETRY);
                }
            },
        }
    }
    set.abort_all();
    end
}
