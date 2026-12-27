mod admission;
mod job;
pub(crate) mod limits;
mod snapshot;

use std::sync::atomic::{AtomicBool, Ordering};

use axum::Json;
use axum::body::Bytes;
use axum::http::{Method, StatusCode, request::Parts};
use axum::response::{IntoResponse, Response};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::db::DegradedReason;
use crate::server::AppState;
use crate::store::{self, reads};

const MAX_COUNTER: i64 = (1 << 53) - 1;
const NOT_FOUND: Failure = Failure::new(404, "not_found", "no such job or operation");
const STOPPING: Failure = Failure::new(503, "stopping", "service is stopping");
const BUSY: Failure = Failure::new(503, "busy", "service is busy");
const INTERNAL: Failure = Failure::new(500, "internal", "the operation could not be completed");
const BAD_JSON: Failure = Failure::new(400, "bad_json", "body is not JSON");

#[derive(Serialize)]
pub(crate) struct Failure {
    #[serde(skip)]
    status: u16,
    error: &'static str,
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(flatten)]
    job: Option<reads::JobState>,
}

type Reply<T = Response> = Result<T, Failure>;

impl Failure {
    pub(crate) const fn new(status: u16, error: &'static str, message: &'static str) -> Self {
        Self {
            status,
            error,
            message,
            reason: None,
            job: None,
        }
    }

    fn invalid(field: &'static str) -> Self {
        Self::new(422, "invalid", field)
    }

    fn degraded(reason: DegradedReason) -> Self {
        Self {
            reason: Some(reason.as_str()),
            ..Self::new(503, "degraded", "database is unavailable")
        }
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        json(self.status, self)
    }
}

fn json(status: u16, shape: impl Serialize) -> Response {
    (
        StatusCode::from_u16(status).expect("known status"),
        Json(shape),
    )
        .into_response()
}

fn conflict(err: &store::Error) -> Option<&'static str> {
    match err {
        store::Error::Refused(
            code @ ("idempotency_conflict"
            | "terminal"
            | "uncertain"
            | "not_retryable"
            | "retry_conflict"
            | "not_awaiting"
            | "hash_mismatch"
            | "contradiction"
            | "not_uncertain"
            | "not_terminal"
            | "stale"),
        ) => Some(code),
        _ => None,
    }
}

pub(crate) fn storage_error(err: store::Error) -> Failure {
    use store::Error::*;
    match err {
        NotFound => NOT_FOUND,
        Busy => BUSY,
        DiskFull => Failure::degraded(DegradedReason::DiskFull),
        Corrupt(_) => Failure::degraded(DegradedReason::DatabaseCorrupt),
        Degraded(reason) => Failure::degraded(reason),
        Refused("stopping") => STOPPING,
        Refused("queue_full") => Failure::new(429, "queue_full", "queue is full"),
        _ => INTERNAL,
    }
}

/// The lock belongs to synchronous work, not to the socket future.
fn storage<T>(
    app: &AppState,
    id: Option<&str>,
    work: impl FnOnce(&mut Connection) -> Result<T, store::Error>,
) -> Reply<T> {
    app.runner
        .with(|conn| match work(conn) {
            Ok(answer) => Ok(Ok(answer)),
            Err(err) => {
                let Some(code) = conflict(&err) else {
                    return Err(err);
                };
                let mut failure = Failure::new(
                    409,
                    code,
                    "the operation conflicts with the stored decision or state",
                );
                // Read conflict details at the same version; faults here also latch.
                failure.job = id.map(|id| reads::job_state(conn, id)).transpose()?;
                Ok(Err(failure))
            }
        })
        .map_err(storage_error)?
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    schema: u8,
    latest_seq: i64,
    unfinished: i64,
}

fn hex(text: &str, size: usize) -> bool {
    text.len() == size && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn decimal(text: &str) -> Option<i64> {
    (text == "0" || (!text.starts_with('0') && text.bytes().all(|b| b.is_ascii_digit())))
        .then(|| text.parse::<i64>().ok().filter(|n| *n <= MAX_COUNTER))
        .flatten()
}

fn episode_id(text: &str) -> bool {
    text.strip_prefix("velody-pod-").is_some_and(|s| hex(s, 32))
}

fn decode<'a, T: Deserialize<'a>>(body: &'a [u8], field: &'static str) -> Reply<T> {
    if body.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
        && let Ok(value) = serde_json::from_slice(body)
    {
        return Ok(value);
    }
    // A type error can come before the syntax error later in the same body.
    Err(
        if body.is_empty() || serde_json::from_slice::<serde_json::Value>(body).is_ok() {
            Failure::invalid(field)
        } else {
            BAD_JSON
        },
    )
}

pub(crate) fn dispatch(
    app: &AppState,
    snapshot_taken: &AtomicBool,
    parts: Parts,
    body: Bytes,
) -> Response {
    route(app, snapshot_taken, parts, body).unwrap_or_else(IntoResponse::into_response)
}

fn route(app: &AppState, gate: &AtomicBool, parts: Parts, body: Bytes) -> Reply {
    storage(app, None, |_| Ok(()))?;
    let method = &parts.method;
    let path = parts.uri.path();
    let wrong_method = || Failure::new(405, "method_not_allowed", "method not allowed here");
    let require_snapshot = || {
        gate.load(Ordering::Acquire)
            .then_some(())
            .ok_or(Failure::new(
                503,
                "snapshot_required",
                "take a snapshot first",
            ))
    };
    match path {
        "/v1/health" if method == Method::GET => {
            let c = storage(app, None, |conn| reads::counters(conn))?;
            Ok(json(
                200,
                Health {
                    status: "ok",
                    schema: 1,
                    latest_seq: c.latest_seq,
                    unfinished: c.unfinished,
                },
            ))
        }
        "/v1/health" => Err(wrong_method()),
        "/v1/jobs" if method == Method::GET => snapshot::get(app, gate, parts.uri.query()),
        "/v1/jobs" if method == Method::POST => {
            require_snapshot()?;
            limits::content_encoding(&parts.headers)?;
            admission::post(app, &parts.headers, &body)
        }
        "/v1/jobs" => Err(wrong_method()),
        _ => {
            let mut segments = path
                .strip_prefix("/v1/jobs/")
                .ok_or(NOT_FOUND)?
                .split('/')
                .peekable();
            let id = segments
                .next()
                .filter(|id| id.strip_prefix("q-").is_some_and(|s| hex(s, 32)))
                .ok_or(NOT_FOUND)?;
            if segments.peek().is_none() {
                return if method == Method::GET {
                    job::inspect(app, id)
                } else {
                    Err(wrong_method())
                };
            }
            let action = job::Action::read(segments).ok_or(NOT_FOUND)?;
            if method != Method::POST {
                return Err(wrong_method());
            }
            require_snapshot()?;
            if action.has_json() {
                limits::content_encoding(&parts.headers)?;
            }
            job::post(app, id, action, &body)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[tokio::test]
    async fn a_full_sqlite_write_freezes_http_and_the_scheduler() {
        let (runner, home) = crate::sched::test_runner("http-disk");
        let app = AppState {
            key: [0; 32],
            port: 0,
            nonces: Arc::new(Mutex::new(crate::auth::NonceCache::new(1))),
            runner,
        };
        let failing = storage(&app, None, |conn| {
            let pages: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
            conn.pragma_update(None, "max_page_count", pages)?;
            conn.execute("INSERT INTO meta VALUES ('full', zeroblob(1048576))", [])?;
            Ok(())
        });
        assert!(matches!(failing, Err(failure) if failure.reason == Some("disk_full")));
        assert!(matches!(
            app.runner.with(|_| Ok(())),
            Err(store::Error::Degraded(DegradedReason::DiskFull))
        ));
        for (method, path) in [(Method::GET, "/v1/health"), (Method::POST, "/v1/jobs")] {
            let req = axum::http::Request::builder()
                .method(method)
                .uri(path)
                .body(())
                .unwrap();
            let response = dispatch(
                &app,
                &AtomicBool::new(true),
                req.into_parts().0,
                Bytes::new(),
            );
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            let body = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["reason"], "disk_full");
        }
        drop(app);
        std::fs::remove_dir_all(home).unwrap();
    }
}
