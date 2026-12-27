use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::Thread;

type Back = Box<dyn FnMut() -> io::Result<()> + Send>;

pub(crate) struct WatchStop {
    stopping: Arc<AtomicBool>,
    thread: Thread,
    done: mpsc::Receiver<()>,
}

impl WatchStop {
    pub(crate) fn start(
        stopping: Arc<AtomicBool>,
        start: impl FnOnce(Arc<AtomicBool>, Back) -> Thread,
    ) -> Self {
        let (sender, done) = mpsc::channel();
        // `watch` returns a Thread, not a JoinHandle. It drops this closure on exit.
        let back = Box::new(move || {
            let _keep_until_exit = &sender;
            Ok(())
        });
        let thread = start(Arc::clone(&stopping), back);
        Self {
            stopping,
            thread,
            done,
        }
    }
}

impl Drop for WatchStop {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.thread.unpark();
        let _ = self.done.recv();
    }
}
