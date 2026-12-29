//! The kit both servers stand on. All state lives on one thread, the loop thread: a `current_thread` runtime with a
//! `LocalSet`, state in `Rc<RefCell<_>>`. As with asyncio, nothing else runs between two awaits.
//!
//! # Cancel
//!
//! asyncio's `task.cancel()` reaches a task once: the await it waits in raises, and the awaits of `finally` and `except`
//! run as usual. A [`Cancel`] here stays cancelled. That is enough, because no place of the Python catches a cancel and
//! goes on: each one cleans up and raises it again (`voice_gateway.py` `ask`, `actions.py` `on_user_text`, `_handle` and
//! `speaks`, `job_queue.py` `_keep`, `stage/models.py` `Gate.enter`). So:
//!
//! * A wait that a cancel must end stands in [`until`]; `?` carries [`Cancelled`] up. Wrap the single wait, not a
//!   function that has something to clean up after a wait of its own: what is dropped does not run on.
//! * What Python does in `finally` or `except CancelledError` is the code after that call, written without the token,
//!   so its waits run to their end. A function that both the usual course and a clean-up call takes the token as an
//!   argument, and the clean-up hands it `&Cancel::new()`. No function reads a token from somewhere else and waits on it.
//! * A shield is a wait without the token. What must finish although he has taken the request back is awaited bare,
//!   then `is_cancelled` is asked. Work that must go on while its asker leaves is a task of a set that is not his.
//! * `asyncio.wait_for` around work with a clean-up is a child token that is cancelled when the time is up, and the
//!   work is awaited to its end; around a single wait it is [`Clock::timeout`].
//! * One difference is left: Python's second `cancel()` breaks off a clean-up, this does not. No place relies on it.

mod cancel;
mod chance;
mod clock;
pub mod handshake;
pub mod journal;
mod not_yet;
mod queue;
pub mod socket;
mod tasks;
mod turnstile;

pub use cancel::{Cancel, Cancelled, until};
pub use chance::{Chance, Ids};
pub use clock::Clock;
pub use not_yet::{NOT_YET_CODE, not_yet};
pub use queue::{Queue, WhenFull};
pub use tasks::{Stop, Task, TaskSet};
pub use turnstile::{Turn, Turnstile};

use tokio::sync::{mpsc, oneshot};

/// What a Python async generator yields: the producer is a task of its own; the channel's end is the generator's, and a
/// receiver that is dropped tells the producer to clean up and stop.
pub type Parts<T> = mpsc::Receiver<Result<T, Stop>>;

/// Another runtime asks the loop thread one thing and gets one answer: the question carries where the answer goes.
/// `None`: the loop is gone, or has dropped the question.
pub async fn ask<Q, A>(to_loop: &mpsc::Sender<Q>, question: impl FnOnce(oneshot::Sender<A>) -> Q) -> Option<A> {
    let (answer, answered) = oneshot::channel();
    to_loop.send(question(answer)).await.ok()?;
    answered.await.ok()
}
