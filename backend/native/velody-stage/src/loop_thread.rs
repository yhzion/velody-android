//! The loop thread: a `current_thread` runtime with a `LocalSet`, where all of the stage's state lives. The files' runtime
//! hands it each upgraded socket over a bounded channel and asks it what it needs to answer a request. A socket stays
//! registered with the files' runtime and is read and written here.

use crate::config::Config;
use crate::state::{Painting, Sleeve, Stage};
use crate::websocket::Admitted;
use crate::{links, painter, paper};
use std::cell::RefCell;
use std::convert::Infallible;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::thread;
use tokio::runtime;
use tokio::sync::{mpsc, oneshot};
use tokio::task::LocalSet;
use velody_logic::sys;
use velody_serve::{Cancel, Clock, Stop, until};

/// So many sockets and questions wait for the loop before the files' side waits too.
const WAITING: usize = 128;

pub(crate) enum ToLoop {
    Socket(Admitted),
    /// Whether a page of this device is the app's.
    Apps {
        device: String,
        answer: oneshot::Sender<bool>,
    },
    /// Whether a phone's screen is on the slides.
    Casting(oneshot::Sender<bool>),
    /// How a painting stands.
    Painting {
        file: PathBuf,
        answer: oneshot::Sender<Option<Painting>>,
    },
    /// Which cover is coming for a song.
    Sleeve {
        title: String,
        artist: String,
        answer: oneshot::Sender<Option<Sleeve>>,
    },
    /// A picture of its own was not made: whoever asks again is not to wait for it.
    NotMade {
        name: String,
        job: Painting,
    },
}

/// The loop thread, from the outside.
pub(crate) struct Loop {
    pub to_loop: mpsc::Sender<ToLoop>,
    /// Ready when the thread is over, however it ended.
    pub ended: oneshot::Receiver<Infallible>,
    stop: Cancel,
    thread: thread::JoinHandle<()>,
}

impl Loop {
    pub(crate) fn start(config: Arc<Config>) -> io::Result<Self> {
        // `asyncio.to_thread` has so many threads.
        let threads = thread::available_parallelism().map_or(1, usize::from).saturating_add(4).min(32);
        let runtime = runtime::Builder::new_current_thread().max_blocking_threads(threads).enable_all().build()?;
        let (to_loop, from_files) = mpsc::channel(WAITING);
        let (alive, ended) = oneshot::channel();
        let stop = Cancel::new();
        let stopped = stop.clone();
        let thread = sys::thread_named("stage-loop", move || {
            let _alive = alive;
            // As the Python on SIGTERM: what runs is dropped where it waits, no clean-up runs and no socket gets a word.
            let _stopped = LocalSet::new().block_on(&runtime, until(&stopped, run(config, from_files)));
            runtime.shutdown_background();
        })?;
        Ok(Self { to_loop, ended, stop, thread })
    }

    /// Ends the thread. The files' runtime must still live: the sockets are registered with it.
    pub(crate) fn end(self) {
        self.stop.cancel();
        // A panic of the thread has been reported by it.
        drop(self.thread.join());
    }
}

async fn run(config: Arc<Config>, mut from_files: mpsc::Receiver<ToLoop>) {
    let stage = Rc::new(RefCell::new(Stage::new(config, Clock::system())));
    #[cfg(feature = "test-hooks")]
    let _never_done = crate::test_hooks::seed(&mut stage.borrow_mut());
    painter::studio(&stage).warm();
    let shelf = stage.borrow().config.data.join("papers");
    stage.borrow().tasks.spawn("paper", |cancel| async move {
        paper::cleanup(shelf, &cancel).await;
        Ok(())
    });
    let messages = async {
        while let Some(message) = from_files.recv().await {
            take(&stage, message);
        }
    };
    // Her quiet life is the server's main task, as today: when it fails, the server ends.
    let cancel = Cancel::new();
    tokio::select! {
        biased;
        () = messages => {}
        ended = links::inner_life(&stage, &cancel) => {
            if let Err(Stop::Failed(why)) = ended {
                sys::report(format_args!("velody-stage: inner life failed: {why}"));
            }
        }
    }
}

/// An answer that nobody waits for any more is dropped.
fn take(stage: &Rc<RefCell<Stage>>, message: ToLoop) {
    match message {
        ToLoop::Socket(admitted) => {
            let shared = Rc::clone(stage);
            stage.borrow().tasks.spawn("socket", |cancel| async move {
                links::serve(shared, admitted, cancel).await;
                Ok(())
            });
        }
        ToLoop::Apps { device, answer } => {
            let shown = stage.borrow().find(&device).is_some_and(|session| session.borrow().apps > 0);
            let _asker_gone = answer.send(shown);
        }
        ToLoop::Casting(answer) => {
            let casting = stage.borrow().casting();
            #[cfg(feature = "test-hooks")]
            let casting = casting || crate::test_hooks::casting();
            let _asker_gone = answer.send(casting);
        }
        ToLoop::Painting { file, answer } => drop(answer.send(making(stage, &file))),
        ToLoop::Sleeve { title, artist, answer } => {
            // The judge's build asks no cover service: what it did not put there, nobody has.
            #[cfg(feature = "test-hooks")]
            let sleeve = stage.borrow().sleeves.get(&(title, artist)).cloned();
            #[cfg(not(feature = "test-hooks"))]
            let sleeve = Some(crate::concept::coming_sleeve(stage, &title, &artist));
            drop(answer.send(sleeve));
        }
        ToLoop::NotMade { name, job } => {
            // One that has waited too long and has not had its turn is not painted any more.
            painter::studio(stage).give_up(&job);
            let stage = stage.borrow();
            let mut painting = stage.painting.borrow_mut();
            if painting.get(&name).is_some_and(|had| had.same_channel(&job)) {
                painting.remove(&name);
            }
        }
    }
}

/// `painter.job(f) or vectors.job(f) or solids.job(f)`.
fn making(stage: &Rc<RefCell<Stage>>, file: &Path) -> Option<Painting> {
    let name = file.file_name()?.to_str()?;
    // A depth map is begun when it is first asked for.
    if name.starts_with("pic-") && name.ends_with(".depth.webp") {
        return painter::studio(stage).job(file);
    }
    let had = stage.borrow().painting.borrow().get(name).cloned();
    had.or_else(|| if name.starts_with("3d-") { stage.borrow().solids.job(file) } else { None })
}
