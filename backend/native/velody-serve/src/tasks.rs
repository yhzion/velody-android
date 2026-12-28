use std::borrow::Cow;
use std::cell::RefCell;
use std::error::Error;
use std::fmt;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::rc::Rc;

use futures_util::FutureExt as _;
use velody_logic::sys;

use crate::{Cancel, Cancelled};

/// Why a task ended before its work was done. Its body says so with `?`.
#[derive(Debug)]
pub enum Stop {
    /// Somebody wanted it so; nothing is reported.
    Cancelled,
    /// The words of the error go to the log: no secret and nothing of his in them.
    Failed(Box<dyn Error + Send + Sync>),
}

impl From<Cancelled> for Stop {
    fn from(_: Cancelled) -> Self {
        Self::Cancelled
    }
}

impl<E: Error + Send + Sync + 'static> From<E> for Stop {
    fn from(error: E) -> Self {
        Self::Failed(Box::new(error))
    }
}

/// One task of a set, for whoever has to end it or to hear that it has ended. A clone is the same task.
#[derive(Clone, Debug)]
pub struct Task {
    cancel: Cancel,
    /// Cancelled when the task is over.
    over: Cancel,
    /// Which task it is.
    serial: Rc<()>,
}

impl Task {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// `a is b`.
    #[must_use]
    pub fn is(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.serial, &other.serial)
    }

    /// `Task.done()`.
    #[must_use]
    pub fn is_done(&self) -> bool {
        self.over.is_cancelled()
    }

    /// Waits until the task is over, however it ended. Put it in [`crate::until`] where the waiter may be cancelled.
    pub async fn done(&self) {
        self.over.cancelled().await;
    }
}

/// Tasks of the loop thread that belong together. A failure or a panic of one is reported by its name and leaves the
/// others alone. Cancel is a request that each body hears where it waits, never `abort`, so that its clean-up runs.
/// When the set is dropped, its tasks are cancelled.
///
/// A set that was cancelled stays so: what is spawned into it later never runs. Where Python cancels tasks and
/// starts new ones after, cancel the [`Task`]s, or take a new set.
#[derive(Debug)]
pub struct TaskSet {
    cancel: Cancel,
    report: fn(fmt::Arguments<'_>),
    tasks: RefCell<Vec<Task>>,
}

impl TaskSet {
    /// `parent` cancels the whole set. `report` takes the line of a task that failed; a server hands `sys::report`.
    #[must_use]
    pub fn new(parent: &Cancel, report: fn(fmt::Arguments<'_>)) -> Self {
        Self { cancel: parent.child_token(), report, tasks: RefCell::default() }
    }

    /// Starts a task; it first runs when the caller waits. `body` is called at once, so what it does before its future happens
    /// now, such as taking a place at a [`crate::Turnstile`]; it gets the token of this task. A task that is cancelled
    /// before its first step never runs, as in asyncio. The future need not be `Send`, and may be wrapped in a
    /// `task_local` scope that carries the request. Only inside a `LocalSet`.
    pub fn spawn<F>(&self, name: impl Into<Cow<'static, str>>, body: impl FnOnce(Cancel) -> F) -> Task
    where
        F: Future<Output = Result<(), Stop>> + 'static,
    {
        let task = Task { cancel: self.cancel.child_token(), over: Cancel::new(), serial: Rc::new(()) };
        let future = body(task.cancel.clone());
        let (name, report, cancel) = (name.into(), self.report, task.cancel.clone());
        let over = task.over.clone().drop_guard();
        // The set holds the task by its two tokens; the handle of tokio would add nothing.
        drop(sys::local(async move {
            let _over = over;
            if cancel.is_cancelled() {
                return;
            }
            match AssertUnwindSafe(future).catch_unwind().await {
                Ok(Ok(()) | Err(Stop::Cancelled)) => {}
                Ok(Err(Stop::Failed(why))) => report(format_args!("task {name}: {why}")),
                // The panic hook has said where.
                Err(_) => report(format_args!("task {name} panicked")),
            }
        }));
        let mut tasks = self.tasks.borrow_mut();
        tasks.retain(|task| !task.is_done());
        tasks.push(task.clone());
        task
    }

    /// Asks every task to end.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Returns once no task of the set is left, those included that are started meanwhile. A task must not join its
    /// own set.
    pub async fn join(&self) {
        loop {
            let running = self.tasks.borrow().iter().find(|task| !task.is_done()).cloned();
            let Some(task) = running else { return };
            task.done().await;
        }
    }

    /// Cancels and waits for the clean-ups.
    pub async fn cancel_and_join(&self) {
        self.cancel();
        self.join().await;
    }
}

impl Drop for TaskSet {
    fn drop(&mut self) {
        self.cancel();
    }
}
