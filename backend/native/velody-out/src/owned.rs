//! Work that goes on when the one who asked has left, as a thread of the Python does: a token that was spent has its new one
//! written down, a copy that was asked for is kept.

use std::sync::{Mutex, PoisonError};
use tokio::{sync::oneshot, task::JoinSet};

/// The tasks of one owner.
#[derive(Default)]
pub(crate) struct Owned(Mutex<JoinSet<()>>);

impl Owned {
    /// Starts `work` at once; what it gives can be heard, or not.
    pub(crate) fn start<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static) -> oneshot::Receiver<T> {
        let (tell, hear) = oneshot::channel();
        let mut tasks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        while tasks.try_join_next().is_some() {}
        tasks.spawn(async move { drop(tell.send(work.await)) });
        hear
    }

    /// Waits until nothing is under way.
    pub(crate) async fn settle(&self) {
        loop {
            let tasks = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
            if tasks.is_empty() {
                return;
            }
            tasks.join_all().await;
        }
    }
}
