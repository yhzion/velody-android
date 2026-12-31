//! A few threads that share the work on the pictures of a video. Whoever hands something in fetches the answer when it is wanted.

use super::video::failed;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Mutex, PoisonError};
use std::thread::Scope;
use velody_work::dance::sync::Failed;

/// As many as the processor cores that this may keep busy.
const THREADS: usize = 4;

type Work<'w> = Box<dyn FnOnce() + Send + 'w>;

pub(super) struct Pool<'w>(SyncSender<Work<'w>>);

pub(super) struct Answer<T>(Receiver<Result<T, Failed>>);

impl<T> Answer<T> {
    pub(super) fn wait(self) -> Result<T, Failed> {
        self.0.recv().unwrap_or_else(|_gone| Err(failed("a thread of the watcher ended")))
    }
}

/// What the threads take from; it outlives them.
pub(super) struct Queue<'w>(Mutex<Receiver<Work<'w>>>);

pub(super) fn queue<'w>() -> (Pool<'w>, Queue<'w>) {
    let (hand_in, work) = sync_channel(64);
    (Pool(hand_in), Queue(Mutex::new(work)))
}

impl<'w> Queue<'w> {
    fn next(&self) -> Option<Work<'w>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).recv().ok()
    }

    /// Threads that work until nobody can hand in anything more.
    pub(super) fn open<'scope>(&'scope self, scope: &'scope Scope<'scope, '_>)
    where
        'w: 'scope,
    {
        for _ in 0..THREADS {
            scope.spawn(|| {
                while let Some(work) = self.next() {
                    work();
                }
            });
        }
    }
}

impl<'w> Pool<'w> {
    pub(super) fn hand_in<T: Send + 'w>(&self, work: impl FnOnce() -> Result<T, Failed> + Send + 'w) -> Answer<T> {
        let (tell, answer) = sync_channel(1);
        let work = Box::new(move || drop(tell.send(work())));
        drop(self.0.send(work));
        Answer(answer)
    }
}
