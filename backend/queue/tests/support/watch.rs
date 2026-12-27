use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::Thread;

type Back = Box<dyn FnMut() -> io::Result<()> + Send>;

pub(crate) struct WatchStop {
    stopping: Arc<AtomicBool>,
    thread: Thread,
    handle: Option<std::thread::JoinHandle<()>>,
    done: mpsc::Receiver<()>,
}

impl WatchStop {
    pub(crate) fn start(
        stopping: Arc<AtomicBool>,
        start: impl FnOnce(Arc<AtomicBool>, Back) -> std::thread::JoinHandle<()>,
    ) -> Self {
        let (sender, done) = mpsc::sync_channel(1);
        // `watch` returns a held JoinHandle; its thread drops this closure on exit.
        let back = Box::new(move || {
            let _keep_until_exit = &sender;
            Ok(())
        });
        let handle = start(Arc::clone(&stopping), back);
        let thread = handle.thread().clone();
        Self {
            stopping,
            thread,
            handle: Some(handle),
            done,
        }
    }
}

impl Drop for WatchStop {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.thread.unpark();
        match self.done.recv() {
            Ok(()) | Err(_) => {}
        }
        if let Some(handle) = self.handle.take() {
            drop(handle.join());
        }
    }
}
