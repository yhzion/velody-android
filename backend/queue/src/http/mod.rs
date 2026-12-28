mod admission;
mod job;
pub(crate) mod limits;
pub(crate) mod news;
mod snapshot;

use std::sync::atomic::Ordering;

use axum::Json;
use axum::body::Bytes;
use axum::http::{Method, StatusCode, request::Parts};
use axum::response::{IntoResponse, Response};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::db::DegradedReason;
use crate::sched::Unwell;
use crate::server::AppState;
use crate::store::{self, reads};

pub(crate) const MAX_COUNTER: i64 = (1 << 53) - 1;
const NOT_FOUND: Failure = Failure::new(404, "not_found", "no such job or operation");
const STOPPING: Failure = Failure::new(503, "stopping", "service is stopping");
const BUSY: Failure = Failure::new(503, "busy", "service is busy");
pub(crate) const INTERNAL: Failure =
    Failure::new(500, "internal", "the operation could not be completed");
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
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(shape)).into_response()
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
        store::Error::Refused(_)
        | store::Error::NotFound
        | store::Error::Busy
        | store::Error::DiskFull
        | store::Error::Corrupt(_)
        | store::Error::Degraded(_)
        | store::Error::Sqlite(_) => None,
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
        Refused("snapshot_required") => {
            Failure::new(503, "snapshot_required", "take a snapshot first")
        }
        Refused("queue_full") => Failure::new(429, "queue_full", "queue is full"),
        Refused(_) | Sqlite(_) => INTERNAL,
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

fn require_snapshot(app: &AppState) -> Result<(), store::Error> {
    app.runner
        .snapshot_taken
        .load(Ordering::Relaxed)
        .then_some(())
        .ok_or(store::Error::Refused("snapshot_required"))
}

fn mutate<T>(
    app: &AppState,
    id: Option<&str>,
    work: impl FnOnce(&mut Connection) -> Result<T, store::Error>,
) -> Reply<T> {
    storage(app, id, |conn| {
        // A recovery may have closed the gate since the route first checked it.
        require_snapshot(app)?;
        work(conn)
    })
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    schema: u8,
    latest_seq: i64,
    unfinished: i64,
}

/// 9.2 operation 11: the counters as of the last committed change, answered also while a
/// write holds the database; stopping, degraded and a failed read are said at once.
fn health(app: &AppState) -> Reply {
    match app.runner.health() {
        Ok(well) => Ok(json(
            200,
            Health {
                status: "ok",
                schema: 1,
                latest_seq: well.latest_seq,
                unfinished: well.unfinished,
            },
        )),
        Err(Unwell::Stopping) => Err(STOPPING),
        Err(Unwell::Degraded(reason)) => Err(Failure::degraded(reason)),
        Err(Unwell::Unreadable) => Err(INTERNAL),
    }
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

pub(crate) fn dispatch(app: &AppState, parts: Parts, body: Bytes) -> Response {
    route(app, parts, body).unwrap_or_else(IntoResponse::into_response)
}

fn route(app: &AppState, parts: Parts, body: Bytes) -> Reply {
    let method = &parts.method;
    let path = parts.uri.path();
    let wrong_method = || Failure::new(405, "method_not_allowed", "method not allowed here");
    // Health never waits for the writer (9.2 operation 11); any other call is refused at
    // once while the service stops or the database is degraded.
    if path != "/v1/health" || *method != Method::GET {
        storage(app, None, |_| Ok(()))?;
    }
    match path {
        "/v1/health" if method == Method::GET => health(app),
        "/v1/health" => Err(wrong_method()),
        "/v1/jobs" if method == Method::GET => snapshot::get(app, parts.uri.query()),
        "/v1/jobs" if method == Method::POST => {
            require_snapshot(app).map_err(storage_error)?;
            limits::require_identity_encoding(&parts.headers)?;
            admission::post(app, &parts.headers, &body)
        }
        "/v1/jobs" => Err(wrong_method()),
        "/v1/news" if method == Method::GET => {
            require_snapshot(app).map_err(storage_error)?;
            news::get(app, parts.uri.query())
        }
        "/v1/news" => Err(wrong_method()),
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
            require_snapshot(app).map_err(storage_error)?;
            if action.has_json() {
                limits::require_identity_encoding(&parts.headers)?;
            }
            job::post(app, id, action, &body)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    fn app(tag: &str) -> (AppState, crate::test_support::TestDir) {
        let (runner, home) = crate::sched::test_runner(tag);
        (
            AppState {
                key: [0; 32],
                port: 0,
                nonces: Arc::new(Mutex::new(crate::auth::NonceCache::new(1))),
                runner,
            },
            home,
        )
    }

    async fn request(
        app: &AppState,
        method: Method,
        path: &str,
        body: Bytes,
    ) -> (u16, serde_json::Value) {
        let req = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .body(())
            .unwrap();
        let reply = dispatch(app, req.into_parts().0, body);
        let status = reply.status().as_u16();
        let bytes = axum::body::to_bytes(reply.into_body(), 4096).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    const SNAPSHOT: &str = "/v1/jobs?after=0&order_no=0";
    const HEALTH: &str = "/v1/health";

    #[tokio::test]
    async fn a_full_sqlite_write_freezes_http_and_closes_the_snapshot_gate() {
        use std::time::Duration;
        let (app, _home) = app("http-disk");
        let job = crate::sched::test_job(&app.runner, "survives", 0);
        assert_eq!(
            request(&app, Method::GET, SNAPSHOT, Bytes::new()).await.0,
            200
        );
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
        for (method, path) in [(Method::GET, HEALTH), (Method::POST, "/v1/jobs")] {
            let (status, body) = request(&app, method, path, Bytes::new()).await;
            assert_eq!(status, 503);
            assert_eq!(body["reason"], "disk_full");
        }
        let _watch = app.runner.test_recovery();
        tokio::time::timeout(Duration::from_secs(2), async {
            while request(&app, Method::GET, HEALTH, Bytes::new()).await.0 != 200 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let post = || request(&app, Method::POST, "/v1/jobs", Bytes::new());
        assert_eq!(post().await.1["error"], "snapshot_required");
        let (status, snapshot) = request(&app, Method::GET, SNAPSHOT, Bytes::new()).await;
        assert_eq!(status, 200);
        assert_eq!(snapshot["jobs"][0]["id"], job);
        assert_eq!(post().await.0, 422);
    }

    #[tokio::test]
    async fn missing_live_schema_freezes_the_runner() {
        for sql in [
            "DROP TABLE jobs",
            "ALTER TABLE jobs RENAME COLUMN state TO former_state",
        ] {
            let (app, home) = app("http-schema");
            crate::db::connect_default(home.join("queue.db"))
                .unwrap()
                .execute_batch(sql)
                .unwrap();
            let (status, body) = request(&app, Method::GET, HEALTH, Bytes::new()).await;
            assert_eq!(status, 503, "{sql}: {body}");
            assert_eq!(body["reason"], "database_corrupt");
            assert!(matches!(
                app.runner.with(|_| Ok(())),
                Err(store::Error::Degraded(DegradedReason::DatabaseCorrupt))
            ));
        }
    }

    #[tokio::test]
    async fn a_foreign_writer_costs_one_second_and_reports_busy() {
        use std::time::{Duration, Instant};
        let (app, home) = app("http-busy");
        let holder = crate::db::connect_default(home.join("queue.db")).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let started = Instant::now();
        let (status, body) = request(&app, Method::GET, SNAPSHOT, Bytes::new()).await;
        assert_eq!(status, 503);
        assert_eq!(body["error"], "busy");
        assert!(body.get("reason").is_none());
        assert!((Duration::from_millis(950)..Duration::from_secs(2)).contains(&started.elapsed()));
    }

    #[tokio::test]
    async fn unusable_records_read_as_lost() {
        use crate::store::Event;
        use serde_json::json;
        use std::fs;
        let (app, home) = app("http-records");
        assert_eq!(
            request(&app, Method::GET, SNAPSHOT, Bytes::new()).await.0,
            200
        );
        let strict_job = |key: &str, event: &str, report| {
            let order = json!({"kind":"example", "match_key":key});
            let id = app
                .runner
                .with(|c| store::admit(c, key, store::Submission::read(&order)))
                .unwrap()
                .id;
            app.runner
                .raise(
                    &id,
                    Event::Start {
                        resource: "cpu1".into(),
                    },
                )
                .unwrap();
            app.runner
                .raise(&id, Event::read(event, report).unwrap())
                .unwrap();
            id
        };
        let id = strict_job("result", "exit_ok", json!({"attempt":1, "result":{}}));
        let result = app
            .runner
            .settings
            .runtime
            .join(&id)
            .join("result/result.txt");
        fs::create_dir_all(result.parent().unwrap()).unwrap();
        let target = home.join("record");
        crate::sys::write_file(&target, "made up").unwrap();
        for n in 0..5 {
            let bytes = if n == 4 {
                b"\xff".as_slice()
            } else {
                b"made up"
            };
            let hash = crate::auth::sha256_hex(bytes);
            let job = strict_job(
                &format!("payload-{n}"),
                "exit_proposal",
                json!({"attempt":1, "effects":[{"n":1,"payload_hash":hash,"receiver":"file_task","keyed":true}]}),
            );
            let payload = app
                .runner
                .settings
                .runtime
                .join(&job)
                .join("payload/effect-1.json");
            fs::create_dir_all(payload.parent().unwrap()).unwrap();
            for path in [&payload, &result] {
                match n {
                    0 => std::os::unix::fs::symlink(&target, path).unwrap(),
                    1 => fs::create_dir(path).unwrap(),
                    2 => {
                        let mut cmd = std::process::Command::new("mkfifo");
                        cmd.arg(path);
                        assert!(crate::sys::status(&mut cmd).unwrap().success());
                    }
                    3 => fs::File::create(path)
                        .unwrap()
                        .set_len((1 << 20) + 1)
                        .unwrap(),
                    _ => crate::sys::write_file(path, bytes).unwrap(),
                }
            }
            let inspect = format!("/v1/jobs/{job}");
            let (status, shown) = request(&app, Method::GET, &inspect, Bytes::new()).await;
            assert_eq!(status, 200, "payload case {n}");
            assert!(shown["effects"][0].get("payload_text").unwrap().is_null());
            let (status, shown) =
                request(&app, Method::GET, &format!("/v1/jobs/{id}"), Bytes::new()).await;
            assert_eq!(status, 200, "result case {n}");
            assert_eq!(shown["result_state"], "lost");
            assert!(shown.get("result_text").unwrap().is_null());
            let approve = format!("{inspect}/effects/1/approve");
            let (status, answer) = request(
                &app,
                Method::POST,
                &approve,
                json!({"payload_hash":hash}).to_string().into(),
            )
            .await;
            assert_eq!(status, 200);
            assert_eq!(answer["state"], "failed");
            assert_eq!(
                request(&app, Method::GET, &inspect, Bytes::new()).await.1["last_code"],
                "payload_lost"
            );
            if n == 1 {
                fs::remove_dir(&result).unwrap();
            } else {
                fs::remove_file(&result).unwrap();
            }
        }
        use std::os::unix::fs::PermissionsExt;
        crate::sys::write_file(&result, "made up").unwrap();
        fs::set_permissions(&result, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::File::open(&result).is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
        {
            let (status, answer) =
                request(&app, Method::GET, &format!("/v1/jobs/{id}"), Bytes::new()).await;
            assert_eq!(status, 500);
            assert_eq!(answer["error"], "internal");
        }
    }

    /// A stream opened before a full disk ends with `: bye`, also when the database came
    /// back before its reader looked (4.6).
    #[tokio::test]
    async fn a_stream_open_across_a_full_disk_ends_with_bye_once_the_disk_is_back() {
        use std::time::Duration;
        let (app, home) = app("news-degraded");
        assert_eq!(
            request(&app, Method::GET, SNAPSHOT, Bytes::new()).await.0,
            200
        );
        // More rows than a reader's queue holds: its task parks on the full queue while the
        // disk is full and comes back, and never sees the database degraded.
        let job = crate::sched::test_job(&app.runner, "backlog", 0);
        let outside = crate::db::connect_default(home.join("queue.db")).unwrap();
        for _ in 0..400 {
            outside
                .execute(
                    "INSERT INTO news (job, state, at, applied)
                     VALUES (?1, 'queued', '2026-12-27T09:00:00Z', '[]')",
                    [&job],
                )
                .unwrap();
        }
        let stream = news::get(&app, Some("after=0")).ok().expect("a stream");
        assert_eq!(stream.status(), StatusCode::OK);
        let body = stream.into_body();
        tokio::time::sleep(Duration::from_millis(100)).await;
        app.runner.degrade(
            DegradedReason::DiskFull,
            "a full disk, made up for the test",
        );
        let _watch = app.runner.test_recovery();
        tokio::time::timeout(Duration::from_secs(2), async {
            while app.runner.degraded() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the database came back");
        let read = axum::body::to_bytes(body, 1 << 20);
        let bytes = tokio::time::timeout(Duration::from_secs(2), read)
            .await
            .expect("the stream went on after the disk came back")
            .unwrap();
        let frames = bytes
            .windows(6)
            .filter(|w| *w == b"data: ".as_slice())
            .count();
        assert!(
            bytes.ends_with(b": bye\n\n"),
            "{frames} frames and no `: bye` at the end"
        );
        assert!(frames <= 401, "{frames} frames");
        // The gate stays closed until a snapshot is taken again (9.4).
        let (status, answer) = request(&app, Method::GET, "/v1/news?after=0", Bytes::new()).await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (503, Some("snapshot_required"))
        );
    }

    /// Under a storm of wakes a reader whose line is gone gives its place back at once,
    /// and one that reads hears its beat every 3 s (9.4, 9.5).
    #[tokio::test]
    async fn a_dead_reader_gives_its_place_back_and_a_living_one_still_beats_under_a_storm() {
        use axum::body::HttpBody;
        use std::pin::Pin;
        use std::sync::atomic::AtomicBool;
        use std::time::{Duration, Instant};
        struct Stop(Arc<AtomicBool>);
        impl Drop for Stop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let (app, _home) = app("news-storm");
        assert_eq!(
            request(&app, Method::GET, SNAPSHOT, Bytes::new()).await.0,
            200
        );
        let open = || {
            news::get(&app, Some("after=0"))
                .ok()
                .expect("a stream")
                .into_body()
        };
        // Three readers whose line is gone at once, and one that reads: the four places
        // are taken, a fifth is refused.
        drop([open(), open(), open()]);
        let mut living = open();
        assert_eq!(
            request(&app, Method::GET, "/v1/news?after=0", Bytes::new())
                .await
                .0,
            503
        );
        // The storm: a thread of its own that says "look" without a pause, until stopped.
        let stop = Arc::new(AtomicBool::new(false));
        let storm = {
            let (run, stop) = (Arc::clone(&app.runner), Arc::clone(&stop));
            crate::sys::thread("storm", move || {
                while !stop.load(Ordering::SeqCst) {
                    run.wake();
                }
            })
            .expect("storm thread")
        };
        let _stop = Stop(Arc::clone(&stop));
        let mut place = false;
        for _ in 0..200 {
            if let Ok(fifth) = news::get(&app, Some("after=0")) {
                place = true;
                drop(fifth);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            place,
            "the places of the dead readers did not come back within 2 s"
        );
        let mut last: Option<Instant> = None;
        for _ in 0..2 {
            let next = std::future::poll_fn(|cx| Pin::new(&mut living).poll_frame(cx));
            let frame = tokio::time::timeout(Duration::from_secs(5), next)
                .await
                .expect("no frame within 5 s under a storm of wakes")
                .unwrap()
                .unwrap()
                .into_data()
                .unwrap();
            assert_eq!(frame, ": beat\n\n");
            if let Some(last) = last {
                let waited = last.elapsed();
                assert!(
                    (Duration::from_millis(2500)..Duration::from_secs(5)).contains(&waited),
                    "the beat came after {waited:?}"
                );
            }
            last = Some(Instant::now());
        }
        stop.store(true, Ordering::SeqCst);
        storm.join().unwrap();
    }
}
