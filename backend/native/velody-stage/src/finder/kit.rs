//! What the finder reaches and keeps: its places, its pools and its tasks (`finder.py`'s module state), and how it fails.

use super::studio::Studio;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::{Semaphore, oneshot, watch};
use velody_logic::director::Object;
use velody_logic::py::raised::Raised;
use velody_logic::sys;
use velody_out::model_choice::{ModelError, Models};
use velody_out::net::OutError;
use velody_serve::{Cancel, Clock, Stop, TaskSet};

/// Why the finder could not; which kind matters to the callers that go on in spite of some.
#[derive(Debug)]
pub(crate) enum Wrong {
    /// What `urllib` raises as `OSError` or `http.client.HTTPException`.
    Net(OutError),
    /// The answer is larger than asked for (`ValueError`).
    Large,
    /// What the Python raises on an answer or a file of the wrong shape.
    Raised(Raised),
    Picture(velody_pil::PilError),
    Store(velody_store::Error),
    File(io::Error),
    Model(ModelError),
    /// `TimeoutError`: nobody answered in time.
    Late,
    /// A program failed, or could not be started.
    Program(String),
    /// The page of the studio or its browser.
    Browser(String),
    /// `Unfit`: this model will never do, however often it is asked for.
    Unfit(&'static str),
    /// A task ended without its answer.
    Gone,
}

impl fmt::Display for Wrong {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Net(why) => write!(out, "{why}"),
            Self::Large => out.write_str("larger than asked for"),
            // What was wrong may hold his words.
            Self::Raised(Raised::Python(name) | Raised::Ours(name, _)) => out.write_str(name),
            Self::Raised(Raised::Pattern(why)) => write!(out, "{why}"),
            Self::Picture(why) => write!(out, "{why}"),
            Self::Store(why) => write!(out, "{}", why.as_python().0),
            Self::File(why) => write!(out, "{}", why.kind()),
            Self::Model(why) => write!(out, "{why}"),
            Self::Late => out.write_str("the model did not answer"),
            Self::Program(why) | Self::Browser(why) => out.write_str(why),
            Self::Unfit(why) => out.write_str(why),
            Self::Gone => out.write_str("the work was given up"),
        }
    }
}

impl std::error::Error for Wrong {}

macro_rules! from {
    ($($variant:ident($of:ty)),*) => {$(
        impl From<$of> for Wrong {
            fn from(why: $of) -> Self {
                Self::$variant(why)
            }
        }
    )*};
}
from!(Raised(Raised), Picture(velody_pil::PilError), Store(velody_store::Error), File(io::Error), Model(ModelError));

impl From<OutError> for Wrong {
    fn from(why: OutError) -> Self {
        if matches!(why, OutError::TooLarge(_)) { Self::Large } else { Self::Net(why) }
    }
}

impl From<serde_json::Error> for Wrong {
    fn from(_why: serde_json::Error) -> Self {
        Self::Raised(Raised::Python("JSONDecodeError"))
    }
}

pub(crate) fn raised(name: &'static str) -> Wrong {
    Wrong::Raised(Raised::Python(name))
}

/// `path.write_bytes(data)`: the whole file or what a crash leaves of it, as Python writes it.
pub(crate) fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    File::create(path)?.write_all(data)
}

/// Runs blocking work of the finder: pictures, the catalogue and files that may be large.
pub(crate) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, Wrong> + Send + 'static) -> Result<T, Wrong> {
    sys::blocking(work).await.map_err(|_gone| Wrong::Gone)?
}

/// `painter.cut`: the key of the photo without its background, or its own.
pub(crate) trait Cutter {
    fn cut(&self, photo: String, patience_s: f64) -> Pin<Box<dyn Future<Output = Result<String, Stop>>>>;
}

/// Where the finder's things are.
pub(crate) struct Places {
    pub materials: PathBuf,
    /// `DATA/finder`: the catalogue, what is known, the tools and the studio's page.
    pub house: PathBuf,
    /// The page's libraries, which the studio loads from files.
    pub vendor: PathBuf,
    /// The model's endpoint.
    pub chat_url: String,
    /// `~/.config/velody/models.json`.
    pub choice: PathBuf,
}

/// A search for a model under way or over (`searching`): `None` until it is.
pub(crate) type Search = watch::Receiver<Option<Result<Option<Object>, Arc<str>>>>;

/// The process state of the finder. `helpers` bounds what may run beside one another, `askers` the questions to the model,
/// `searches` the searches for models, as Python's three pools do.
pub(crate) struct Kit {
    pub places: Places,
    pub clock: Clock,
    pub cutter: Rc<dyn Cutter>,
    pub models: Models,
    pub helpers: Arc<Semaphore>,
    pub askers: Arc<Semaphore>,
    pub searches: Arc<Semaphore>,
    /// Work that goes on when the one who asked has left, as the threads of the pools do.
    tasks: TaskSet,
    pub searching: RefCell<HashMap<String, Search>>,
    pub studio: tokio::sync::Mutex<Studio>,
}

impl Kit {
    pub(crate) fn new(places: Places, clock: Clock, cutter: Rc<dyn Cutter>) -> Rc<Self> {
        // Only who is asked is read from it, which reads the file; the question goes to `chat_url`.
        let models = Models::new(velody_out::model_choice::BASE_URL, places.choice.clone());
        Rc::new(Self {
            places,
            clock,
            cutter,
            models,
            helpers: Arc::new(Semaphore::new(48)),
            askers: Arc::new(Semaphore::new(32)),
            searches: Arc::new(Semaphore::new(4)),
            tasks: TaskSet::new(&Cancel::new(), sys::report),
            searching: RefCell::default(),
            studio: tokio::sync::Mutex::default(),
        })
    }

    /// Runs `work` to its end whether or not somebody waits for it; `pool` bounds how many at once, the first asked first.
    pub(crate) fn submit<T: 'static>(
        &self,
        pool: Option<&Arc<Semaphore>>,
        work: impl Future<Output = T> + 'static,
    ) -> oneshot::Receiver<T> {
        let (tell, hear) = oneshot::channel();
        let pool = pool.map(Arc::clone);
        self.tasks.spawn("finder", |_cancel| async move {
            let _place = match pool {
                Some(pool) => Some(pool.acquire_owned().await?),
                None => None,
            };
            // Nobody may be left to hear it.
            drop(tell.send(work.await));
            Ok(())
        });
        hear
    }

    /// Waits for what goes on after its askers.
    #[allow(dead_code, reason = "the judge and tests wait for it; the server does not")]
    pub(crate) async fn settle(&self) {
        self.tasks.join().await;
    }
}

/// The finder's part of the stage, made when first asked for.
#[derive(Default)]
pub(crate) struct Process {
    kit: OnceCell<Rc<Kit>>,
}

impl Process {
    pub(crate) fn kit(&self, make: impl FnOnce() -> Rc<Kit>) -> Rc<Kit> {
        Rc::clone(self.kit.get_or_init(make))
    }
}

/// Whoever holds the finder: the stage, or a judge's stand-in for it.
pub(crate) trait Staged {
    fn kit(this: &Rc<RefCell<Self>>) -> Rc<Kit>;
}
