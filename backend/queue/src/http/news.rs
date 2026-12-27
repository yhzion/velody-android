//! `GET /v1/news?after=<seq>` (design 9.4): the stream by which a gateway learns what
//! became of its jobs. The file is the truth and a wake only says "look": a reader
//! subscribes before its first read, then sends the rows above what it has sent, in order,
//! whoever wrote them. A reader holds at most 256 events; one that stops reading is closed
//! by the wire's write timer (`limits::wire`), and its place goes with its task.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use hyper::body::Frame;
use serde::Serialize;
use tokio::sync::OwnedSemaphorePermit;
use tokio::sync::broadcast::Receiver;
use tokio::sync::mpsc::{self, error::TrySendError};
use tokio::time::Instant;
use tracing::warn;

use crate::sched::Runner;
use crate::store::{Error, reads};

use super::{AppState, Failure, Reply, decimal, json, storage};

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
        .map_err(|_| Failure::new(503, "too_many_streams", "four streams are open"))?;
    let after = match storage(app, None, |conn| reads::gone(conn, cursor))? {
        Ok(after) => after,
        Err(list) => {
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
    // Subscribed here, before the first read of the task: a commit made in between is
    // seen either way.
    let woke = runner.news.subscribe();
    tokio::spawn(read(runner, woke, tx, after, place));
    let mut response = Response::new(Body::new(Frames(rx)));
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
    mut woke: Receiver<()>,
    tx: mpsc::Sender<Bytes>,
    mut sent: i64,
    _place: OwnedSemaphorePermit,
) {
    let mut beat = Instant::now() + BEAT;
    loop {
        // What the queue has room for, at most 256: a reader holds no more than that. The
        // lock is taken on a thread of the blocking pool and never over an await.
        let limit = tx.capacity().clamp(1, MAX_QUEUED) as i64;
        let reading = tokio::task::spawn_blocking({
            let run = Arc::clone(&run);
            move || run.with(|conn| reads::news(conn, sent, limit))
        });
        let rows = match reading.await {
            Ok(Ok(Some(rows))) => rows,
            // Stopping, degraded or overtaken by pruning: the reader comes back by the
            // handshake.
            Ok(Ok(None)) | Ok(Err(Error::Refused("stopping") | Error::Degraded(_))) => {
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
                // Lagged is a wake too: the file is the truth.
                _ = woke.recv() => {}
                // The socket is gone: the place goes back at once, not at the next beat.
                _ = tx.closed() => return,
                _ = tokio::time::sleep_until(beat) => {
                    beat = Instant::now() + BEAT;
                    // A full queue belongs to a reader that does not read: it gets no beat.
                    if matches!(
                        tx.try_send(Bytes::from_static(BEAT_FRAME)),
                        Err(TrySendError::Closed(_))
                    ) {
                        return;
                    }
                }
            }
        } else {
            for row in rows {
                let data = serde_json::to_string(&row).expect("a row of news serializes");
                if tx
                    .send(Bytes::from(format!("data: {data}\n\n")))
                    .await
                    .is_err()
                {
                    return;
                }
                sent = row.seq;
            }
            beat = Instant::now() + BEAT;
        }
    }
}

/// `: bye` is the last frame where it can still be written (9.4): a full queue belongs to
/// a reader that does not read. The end of the body ends the stream either way.
fn bye(tx: &mpsc::Sender<Bytes>) {
    let _ = tx.try_send(Bytes::from_static(BYE_FRAME));
}

/// The queue of one reader as a body: a frame per event, of a size hyper cannot know.
struct Frames(mpsc::Receiver<Bytes>);

impl HttpBody for Frames {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.0
            .poll_recv(cx)
            .map(|frame| frame.map(|data| Ok(Frame::data(data))))
    }
}
