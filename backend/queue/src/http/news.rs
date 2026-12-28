//! `GET /v1/news?after=<seq>` (design 9.4): the stream by which a gateway learns what
//! became of its jobs. The file is the truth and a wake only says "look": a reader
//! subscribes before its first read, then sends the rows above what it has sent, in order,
//! whoever wrote them. A reader holds at most 256 events; one that stops reading is closed
//! by the wire's write timer (`limits::wire`), and its place goes with its task.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use hyper::body::Frame;
use serde::Serialize;
use tokio::sync::OwnedSemaphorePermit;
use tokio::sync::mpsc::{self, error::TrySendError};
use tokio::sync::watch::Receiver;
use tokio::time::Instant;
use tracing::warn;

use crate::sched::Runner;
use crate::store::{Error, reads};

use super::{AppState, Failure, Reply, decimal, json, require_snapshot, storage};

/// 9.4: four streams, and at most 256 queued events per reader.
pub(crate) const MAX_STREAMS: usize = 4;
const MAX_QUEUED: usize = 256;
/// `: beat` every 3 s: a gateway that hears nothing for 10 s clears its pills (9.5).
const BEAT: Duration = Duration::from_secs(3);
const BEAT_FRAME: &[u8] = b": beat\n\n";
const BYE_FRAME: &[u8] = b": bye\n\n";

/// The answer to a cursor that is gone: why, and what the handshake lists.
#[derive(Serialize)]
struct Gone<'a> {
    error: &'static str,
    message: &'static str,
    #[serde(flatten)]
    list: &'a reads::Gone,
}

#[expect(
    clippy::significant_drop_tightening,
    reason = "the stream permit is moved into the reader task and released when that task ends"
)]
pub(super) fn get(app: &AppState, query: Option<&str>) -> Reply {
    let invalid = || Failure::invalid("snapshot");
    let pairs: Vec<(&str, &str)> = match query {
        None | Some("") => Vec::new(),
        Some(text) => text
            .split('&')
            .map(|term| term.split_once('='))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(invalid)?,
    };
    let mut cursors = pairs.iter().filter(|(name, _)| *name == "after");
    // Missing, or named twice: there is no cursor to start from.
    let cursor = match (cursors.next(), cursors.next()) {
        (Some((_, text)), None) => Some(decimal(text).ok_or_else(invalid)?),
        _ => None,
    };
    if pairs.iter().any(|(name, _)| *name != "after") {
        return Err(invalid());
    }
    let place = app
        .runner
        .streams
        .clone()
        .try_acquire_owned()
        .map_err(|error| {
            tracing::debug!("stream slot: {error}");
            Failure::new(503, "too_many_streams", "four streams are open")
        })?;
    // Under the lock, with the gate (9.4): where the reader starts, and the number of the
    // degrading the stream begins under (4.6).
    let (era, after) = match storage(app, None, |conn| {
        require_snapshot(app)?;
        Ok((
            app.runner.degrades.load(Ordering::Relaxed),
            reads::gone(conn, cursor)?,
        ))
    })? {
        (era, Ok(after)) => (era, after),
        (_, Err(list)) => {
            return Ok(json(
                410,
                Gone {
                    error: "gone",
                    message: "these news are gone; take the snapshot",
                    list: &list,
                },
            ));
        }
    };
    let (tx, rx) = mpsc::channel(MAX_QUEUED);
    let runner = Arc::clone(&app.runner);
    let woke = runner.news.subscribe();
    let task = crate::sys::task(read(runner, woke, tx, era, after, place));
    let mut response = Response::new(Body::new(Frames { rx, task }));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    // The stream is the last answer of its connection: its end closes the line.
    response
        .headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));
    Ok(response)
}

/// One reader: the rows above `sent`, then a wake or the beat, until the socket is gone or
/// the stream must end. The place goes with the task.
async fn read(
    run: Arc<Runner>,
    mut woke: Receiver<u64>,
    tx: mpsc::Sender<Bytes>,
    era: u64,
    mut sent: i64,
    _place: OwnedSemaphorePermit,
) {
    let mut beat = Instant::now()
        .checked_add(BEAT)
        .unwrap_or_else(Instant::now);
    loop {
        // Marked as seen before the file is read: a wake that comes during the read is kept.
        woke.borrow_and_update();
        // What the queue has room for, at most 256: a reader holds no more than that. The
        // lock is taken on a thread of the blocking pool and never over an await; the
        // number of the degrading is read under it, as the rows are.
        let limit = i64::try_from(tx.capacity().clamp(1, MAX_QUEUED)).unwrap_or(i64::MAX);
        let reading = crate::sys::blocking({
            let run = Arc::clone(&run);
            move || {
                run.with(|conn| {
                    Ok((
                        run.degrades.load(Ordering::Relaxed),
                        reads::news(conn, sent, limit)?,
                    ))
                })
            }
        });
        let rows = match reading.await {
            Ok(Ok((now, Some(rows)))) if now == era => rows,
            // Degraded since the stream began, also when the database is back (4.6);
            // stopping or overtaken by pruning: the reader comes back by the handshake.
            Ok(Ok(_)) | Ok(Err(Error::Refused("stopping") | Error::Degraded(_))) => {
                return bye(&tx);
            }
            Ok(Err(e)) => {
                warn!("a stream of news ends: {e}");
                return bye(&tx);
            }
            Err(e) => return warn!("the news cannot be read: {e}"),
        };
        if rows.is_empty() {
            tokio::select! {
                biased;
                // The socket is gone: the place goes back at once, not at the next beat.
                _ = tx.closed() => return,
                _ = tokio::time::sleep_until(beat) => {
                    beat = Instant::now()
                        .checked_add(BEAT)
                        .unwrap_or_else(Instant::now);
                    // A full queue belongs to a reader that does not read: it gets no beat.
                    if matches!(
                        tx.try_send(Bytes::from_static(BEAT_FRAME)),
                        Err(TrySendError::Closed(_))
                    ) {
                        return;
                    }
                }
                // A wake says "look" (9.4): many that came are one, and the file is the truth.
                _ = woke.changed() => {}
            }
        } else {
            for row in rows {
                let Ok(data) = serde_json::to_string(&row) else {
                    warn!("a row of news does not serialize");
                    return bye(&tx);
                };
                if tx
                    .send(Bytes::from(format!("data: {data}\n\n")))
                    .await
                    .is_err()
                {
                    return;
                }
                sent = row.seq;
            }
            beat = Instant::now()
                .checked_add(BEAT)
                .unwrap_or_else(Instant::now);
        }
    }
}

/// `: bye` is the last frame where it can still be written (9.4): a full queue belongs to
/// a reader that does not read. The end of the body ends the stream either way.
fn bye(tx: &mpsc::Sender<Bytes>) {
    if let Err(error) = tx.try_send(Bytes::from_static(BYE_FRAME)) {
        tracing::debug!("bye not queued: {error}");
    }
}

/// The queue of one reader as a body: a frame per event, of a size hyper cannot know.
struct Frames {
    rx: mpsc::Receiver<Bytes>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Frames {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl HttpBody for Frames {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.rx
            .poll_recv(cx)
            .map(|frame| frame.map(|data| Ok(Frame::data(data))))
    }
}

#[cfg(test)]
mod guard_streams {
    use super::*;
    use crate::auth::NonceCache;
    use crate::db::DegradedReason;
    use std::sync::Mutex;
    use tokio::time::{timeout, timeout_at};

    /// A runner on a fresh folder whose snapshot gate is open.
    fn app(tag: &str) -> (AppState, crate::test_support::TestDir) {
        let (runner, home) = crate::sched::test_runner(tag);
        let app = AppState {
            key: [0; 32],
            port: 0,
            nonces: Arc::new(Mutex::new(NonceCache::new(1))),
            runner,
        };
        let request = axum::http::Request::get("/v1/jobs?after=0&order_no=0")
            .body(())
            .unwrap();
        let reply = super::super::dispatch(&app, request.into_parts().0, Bytes::new());
        assert_eq!(reply.status().as_u16(), 200);
        (app, home)
    }

    /// The next frame of a stream, or `None` when it ended.
    async fn next(body: &mut Body) -> Option<Bytes> {
        std::future::poll_fn(|cx| Pin::new(&mut *body).poll_frame(cx))
            .await?
            .ok()?
            .into_data()
            .ok()
    }

    /// Every reader beats, and one wake reaches every reader (9.4, 9.5).
    #[tokio::test]
    async fn every_reader_beats_and_hears_one_wake() {
        let (app, _home) = app("news-wake");
        let mut bodies: Vec<Body> = (0..MAX_STREAMS)
            .map(|_| get(&app, Some("after=0")).ok().unwrap().into_body())
            .collect();
        let mut wrong = Vec::new();
        let by = Instant::now() + Duration::from_millis(4200);
        for (reader, body) in bodies.iter_mut().enumerate() {
            let frame = timeout_at(by, next(body)).await.ok().flatten();
            if frame.as_deref() != Some(BEAT_FRAME) {
                wrong.push(format!(
                    "reader {reader}: expected initial beat, got {frame:?}"
                ));
            }
        }
        let job = crate::sched::test_job(&app.runner, "one-wake", 0);
        app.runner.wake();
        let by = Instant::now() + Duration::from_secs(1);
        for (reader, body) in bodies.iter_mut().enumerate() {
            let frame = timeout_at(by, next(body)).await.ok().flatten();
            let heard = frame.as_ref().is_some_and(|bytes| {
                bytes.starts_with(b"data: ") && String::from_utf8_lossy(bytes).contains(&job)
            });
            if !heard {
                wrong.push(format!(
                    "reader {reader}: the wake did not bring the job, got {frame:?}"
                ));
            }
        }
        assert_eq!(
            wrong,
            Vec::<String>::new(),
            "every reader beats and hears one wake"
        );
    }

    /// A scheduler that wakes the readers without a pause does not silence them (9.4): each
    /// still beats, and gives its place back when its socket goes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_storm_of_wakes_starves_no_beat() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let (app, _home) = app("news-storm");
        let mut bodies: Vec<Body> = (0..MAX_STREAMS)
            .map(|_| get(&app, Some("after=0")).ok().unwrap().into_body())
            .collect();
        let calm = Arc::new(AtomicBool::new(false));
        let storm = crate::sys::thread("test-storm", {
            let (runner, calm) = (Arc::clone(&app.runner), Arc::clone(&calm));
            move || {
                while !calm.load(Ordering::Relaxed) {
                    runner.wake();
                }
            }
        })
        .unwrap();
        let by = Instant::now() + Duration::from_millis(4200);
        let mut silent = Vec::new();
        for (reader, body) in bodies.iter_mut().enumerate() {
            let frame = timeout_at(by, next(body)).await.ok().flatten();
            if frame.as_deref() != Some(BEAT_FRAME) {
                silent.push(reader);
            }
        }
        calm.store(true, Ordering::Relaxed);
        storm.join().unwrap();
        assert_eq!(
            silent,
            Vec::<usize>::new(),
            "every reader beats while the wakes do not stop"
        );
    }

    /// A stream opened under one era ends with `: bye` when the database was degraded and
    /// came back before the reader looked, also when it never saw the database degraded
    /// (4.6).
    #[tokio::test(flavor = "current_thread")]
    async fn a_stream_of_a_former_era_ends_with_bye() {
        let (app, _home) = app("news-era");
        let mut body = get(&app, Some("after=0")).ok().unwrap().into_body();
        // Nothing of the reader runs on this thread until the database is back.
        app.runner.degrade(
            DegradedReason::DiskFull,
            "a full disk, made up for the test",
        );
        let _watch = app.runner.test_recovery();
        let by = std::time::Instant::now() + Duration::from_secs(2);
        while app.runner.degraded() && std::time::Instant::now() < by {
            crate::sys::sleep(Duration::from_millis(5));
        }
        assert!(
            !app.runner.degraded(),
            "test database must recover before the reader runs"
        );
        let ending = timeout(Duration::from_secs(1), async {
            (next(&mut body).await, next(&mut body).await)
        })
        .await
        .ok();
        assert_eq!(
            ending,
            Some((Some(Bytes::from_static(BYE_FRAME)), None)),
            "a stream of a former era ends with bye"
        );
    }
}
