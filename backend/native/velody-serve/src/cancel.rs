use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;

/// A cancel as a value; `child_token` gives one that is cancelled with its parent. What it means: the head of the crate.
pub use tokio_util::sync::CancellationToken as Cancel;

/// The wait was broken off, as by `asyncio.CancelledError`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

/// Waits for `future` unless `cancel` comes first.
///
/// The future is asked first, so what is ready at once wins even over a cancel, as a Python await that does not
/// suspend. After it had to wait, the cancel wins: asyncio raises in a task that was cancelled before it ran again,
/// although what it waited for has come meanwhile.
pub async fn until<F: Future>(cancel: &Cancel, future: F) -> Result<F::Output, Cancelled> {
    let mut future = pin!(future);
    let mut cancelled = pin!(cancel.cancelled());
    let mut waited = false;
    poll_fn(|cx| {
        if waited && cancel.is_cancelled() {
            return Poll::Ready(Err(Cancelled));
        }
        if let Poll::Ready(out) = future.as_mut().poll(cx) {
            return Poll::Ready(Ok(out));
        }
        waited = true;
        cancelled.as_mut().poll(cx).map(|()| Err(Cancelled))
    })
    .await
}
