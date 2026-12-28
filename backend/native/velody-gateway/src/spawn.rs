//! The one way a task of the gateway is started. Python's `ContextVar` of `handover` (`handover.py:40`) goes with
//! `create_task`; here the request a task works for goes with [`Tasks::spawn`] to all that the task starts. A test
//! (`tests/requests.rs`) keeps the crate from starting a task any other way, for such a task would know no request.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use velody_serve::{Cancel, Cancelled, Stop, Task, TaskSet, until};

use crate::handover::Handed;
use crate::log;

tokio::task_local! {
    static HERE: Here;
}

struct Here {
    me: TaskRef,
    /// Its cancel was heard at one of its waits. asyncio raises it once: the clean-up that follows waits undisturbed.
    heard: Cell<bool>,
    handed: RefCell<Option<Rc<Handed>>>,
    held_back: RefCell<Option<Hold>>,
}

/// `asyncio.current_task()`, for whoever has to tell it from another, stop it, or know that it has ended.
#[derive(Clone, Debug)]
pub struct TaskRef {
    number: u64,
    cancel: Cancel,
    /// Cancelled when the task is over.
    over: Cancel,
}

impl PartialEq for TaskRef {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number
    }
}

impl Eq for TaskRef {}

impl TaskRef {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Returns once the task is over, however it ended.
    pub async fn done(&self) {
        self.over.cancelled().await;
    }
}

/// Tasks that belong together, as `velody_serve::TaskSet`, each carrying the request of whoever starts it.
#[derive(Debug)]
pub struct Tasks(TaskSet);

impl Tasks {
    /// `parent` cancels the whole set.
    #[must_use]
    pub fn new(parent: &Cancel) -> Self {
        Self(TaskSet::new(parent, log::task_failed))
    }

    /// `asyncio.create_task`: the task first runs when the caller waits, and works for the request the caller works for.
    /// `body` is called at once, so what it does before its future happens now and as the caller; it gets the token of
    /// the task. Only inside a `LocalSet`.
    pub fn spawn<F>(&self, name: impl Into<Cow<'static, str>>, body: impl FnOnce(Cancel) -> F) -> Task
    where
        F: Future<Output = Result<(), Stop>> + 'static,
    {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let handed = current();
        self.0.spawn(name, |cancel| {
            let over = Cancel::new();
            let ended = over.clone().drop_guard();
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let here = Here {
                me: TaskRef { number, cancel: cancel.clone(), over },
                heard: Cell::new(false),
                handed: RefCell::new(handed),
                held_back: RefCell::default(),
            };
            let body = body(cancel);
            // the guard goes with the future, also with one that is cancelled before it ever ran
            HERE.scope(here, async move {
                let _ended = ended;
                body.await
            })
        })
    }

    /// Asks every task to end. What is spawned after that never runs.
    pub fn cancel(&self) {
        self.0.cancel();
    }
}

/// An innermost `await` of the running task, such as a sleep, a lock, a channel, a socket: `Err` when the task is cancelled
/// while it waits, as asyncio raises `CancelledError` where the task stands. `?` carries it up; what Python has in `finally`
/// is the code after it, and may wait again. What Python shields waits without this.
pub async fn wait<F: Future>(future: F) -> Result<F::Output, Cancelled> {
    let cancel = HERE.try_with(|here| (!here.heard.get()).then(|| here.me.cancel.clone())).ok().flatten();
    let Some(cancel) = cancel else { return Ok(future.await) };
    let out = until(&cancel, future).await;
    if out.is_err() {
        HERE.with(|here| here.heard.set(true));
    }
    out
}

/// `await task`: a cancel of the running task goes on to `task`, whose clean-up is waited for.
pub async fn join(task: &Task) -> Result<(), Cancelled> {
    let ended = wait(task.done()).await;
    if ended.is_err() {
        task.cancel();
        task.done().await;
    }
    ended
}

/// The running task has had its cancel by another way than [`wait`], as when its request is taken back and
/// `sentence_over` ends: asyncio raises it once, so the clean-up that follows waits undisturbed.
pub(crate) fn heard() {
    HERE.try_with(|here| here.heard.set(true)).unwrap_or_default();
}

/// The request the running task works for; `None` for one that did not come through the microphone (`handover.current`).
#[must_use]
pub fn current() -> Option<Rc<Handed>> {
    HERE.try_with(|here| here.handed.borrow().clone()).ok().flatten()
}

/// The running task; `None` outside one of [`Tasks`].
#[must_use]
pub fn this_task() -> Option<TaskRef> {
    HERE.try_with(|here| here.me.clone()).ok()
}

/// From here on the running task works for `handed`, and so does whatever it starts. Returns the task; `None`
/// outside one.
pub(crate) fn works_for(handed: &Rc<Handed>) -> Option<TaskRef> {
    HERE.try_with(|here| {
        *here.handed.borrow_mut() = Some(Rc::clone(handed));
        here.me.clone()
    })
    .ok()
}

/// What a task waits for before a sound of hers, besides the end of his sentence: a voice that reads a question aloud
/// sets it for itself (`handover.held_back`). What it starts does not inherit it.
pub type Hold = Rc<dyn Fn() -> bool>;

pub(crate) fn hold_back(holds: Hold) {
    // outside a task there is nothing that would look
    let _outside = HERE.try_with(|here| *here.held_back.borrow_mut() = Some(holds));
}

/// Whether the running task is to hold its voice back now.
#[must_use]
pub(crate) fn held_back() -> bool {
    let holds = HERE.try_with(|here| here.held_back.borrow().clone()).ok().flatten();
    holds.is_some_and(|holds| holds())
}
