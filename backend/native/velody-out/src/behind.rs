//! What was asked goes on when the one who asked has left, as the threads of the Python did (`asyncio.to_thread`): the service has
//! the request already, and what it answers may still be of use.

use std::{
    future::Future,
    sync::{Mutex, PoisonError},
};
use tokio::{sync::oneshot, task::JoinSet};

/// The askings of one client that are under way; dropping it ends them.
#[derive(Default)]
pub(crate) struct Behind(Mutex<JoinSet<()>>);

impl Behind {
    /// Starts `work` at once; it is finished even when nobody waits for what it gives.
    pub(crate) fn start<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static) -> oneshot::Receiver<T> {
        let (tell, hear) = oneshot::channel();
        let mut under_way = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        while under_way.try_join_next().is_some() {}
        under_way.spawn(async move { drop(tell.send(work.await)) });
        hear
    }

    /// Waits for what is still being asked.
    pub(crate) async fn settle(&self) {
        let under_way = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        under_way.join_all().await;
    }
}
