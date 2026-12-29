//! W7 and W8, what of `point_dance.py` runs inside the stage: looking for a dance, and the point of a song for a play. The
//! looking and the learning themselves are `velody_work::dance`.

use crate::lookup::house::Homes as _;
use crate::state::Stage;
use serde_json::Value;
use std::cell::{OnceCell, RefCell};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::mpsc;
use velody_logic::director::Object;
use velody_logic::sys;
use velody_serve::{Cancel, Stop, until};
use velody_work::dance::judge::Judge;
use velody_work::dance::point::{self, Dancing, Halt, Places, Scouts};
use velody_work::dance::study::{self, Learnings, Playing};

/// `_asked` and `_ahead`, `_Learning.under_way` and `_one`.
#[derive(Default)]
pub(crate) struct Process {
    scouts: Rc<Scouts>,
    learnings: Rc<Learnings>,
    dancing: OnceCell<Arc<Dancing>>,
}

/// What has to be known of the recording (`Song`).
pub(crate) struct Song {
    pub audio: PathBuf,
    pub beats: Object,
    pub lines: Vec<Value>,
}

/// Why there is no dance of a song.
pub(crate) enum NoDance {
    Unlearned(String),
    Stop(Stop),
}

/// Waits for the measurements.
pub(crate) type Heard = Pin<Box<dyn Future<Output = Result<Song, NoDance>>>>;

impl From<Stop> for NoDance {
    fn from(stop: Stop) -> Self {
        Self::Stop(stop)
    }
}

/// What of the learning ends a task of the stage.
fn stopped(why: Halt) -> Stop {
    Stop::Failed(why.to_string().into())
}

fn unlearned(why: Halt) -> NoDance {
    match why {
        Halt::Unlearned { why, .. } => NoDance::Unlearned(why),
        why @ (Halt::Broken(_) | Halt::Crash(_)) => NoDance::Stop(stopped(why)),
    }
}

/// What the learning reaches, made when a dance is first asked about.
fn dancing(stage: &Rc<RefCell<Stage>>) -> Result<Arc<Dancing>, Stop> {
    if let Some(dancing) = stage.borrow().dance.dancing.get() {
        return Ok(Arc::clone(dancing));
    }
    let house = stage.house().map_err(|why| Stop::Failed(format!("{why:?}").into()))?;
    let songs = crate::songs::fetcher(stage);
    let stage = stage.borrow();
    let config = &stage.config;
    let dancing = Arc::new(Dancing {
        places: Places::new(&config.data, config.dance.clone(), config.scripts.clone()),
        songs,
        lookups: Arc::clone(&house.web),
        judge: Judge::from_env(),
    });
    Ok(Arc::clone(stage.dance.dancing.get_or_init(|| dancing)))
}

fn scouts(stage: &Rc<RefCell<Stage>>) -> Rc<Scouts> {
    Rc::clone(&stage.borrow().dance.scouts)
}

/// Reads files beside the loop.
async fn read<T: Send + 'static>(work: impl FnOnce() -> Result<T, Halt> + Send + 'static) -> Result<T, Stop> {
    sys::blocking(work).await?.map_err(stopped)
}

async fn file_of(dancing: &Arc<Dancing>, track: &Object) -> Result<Option<PathBuf>, Stop> {
    let (dancing, track) = (Arc::clone(dancing), track.clone());
    read(move || point::known(&dancing.places, &track)).await
}

/// The file of a song, by its recording, by its name or by another name of it.
pub(crate) async fn known(stage: &Rc<RefCell<Stage>>, track: &Object) -> Option<PathBuf> {
    let found = async { file_of(&dancing(stage)?, track).await }.await;
    found.unwrap_or_else(|why| {
        sys::report(format_args!("the dance of a song cannot be looked for: {why:?}"));
        None
    })
}

/// The cheap part of learning, begun beside whatever else happens.
pub(crate) fn scout(stage: &Rc<RefCell<Stage>>, track: &Object, learning: bool) {
    let looked = dancing(stage).and_then(|dancing| scouts(stage).scout(&dancing, track, learning).map(drop).map_err(stopped));
    if let Err(why) = looked {
        sys::report(format_args!("the videos of a song cannot be looked for: {why:?}"));
    }
}

/// He wants to see the dance of this song: what there is of it now, "known", "new" or "failed".
pub(crate) async fn asked_for(stage: &Rc<RefCell<Stage>>, track: Object, cancel: &Cancel) -> Result<String, Stop> {
    let dancing = dancing(stage)?;
    let scouts = scouts(stage);
    scouts.asked(&track).map_err(stopped)?;
    if until(cancel, file_of(&dancing, &track)).await??.is_some() {
        return Ok("known".to_owned());
    }
    let before = scouts.try_again(&dancing, &track).map_err(stopped)?;
    Ok(if before { "failed" } else { "new" }.to_owned())
}

/// A dance song has a point choreography, a ballad none; one whose dance he has asked to see is danced.
pub(crate) fn is_danced(stage: &Rc<RefCell<Stage>>, track: &Object, sheet: Option<&Object>) -> Result<bool, Stop> {
    scouts(stage).is_danced(track, sheet).map_err(stopped)
}

/// The point of a song, for the page (`of`): at once when it was learned before, else as soon as it is known. Dropping the
/// receiver, or `cancel`, ends the learning if nobody else takes it up.
pub(crate) fn of(
    stage: &Rc<RefCell<Stage>>,
    track: Object,
    heard: Heard,
    playing: Box<dyn Fn() -> bool>,
    cancel: &Cancel,
) -> mpsc::Receiver<Result<Object, NoDance>> {
    let (tell, points) = mpsc::channel(1);
    let (shared, cancel) = (Rc::clone(stage), cancel.clone());
    stage.borrow().tasks.spawn("point dance", |_own| async move {
        let ask = Ask { stage: shared, track, tell, cancel };
        if let Err(why) = Box::pin(ask.run(heard, Rc::from(playing))).await {
            // one who has left hears nothing
            drop(ask.tell.send(Err(why)).await);
        }
        Ok(())
    });
    points
}

/// One who asks for the point of a song.
struct Ask {
    stage: Rc<RefCell<Stage>>,
    track: Object,
    tell: mpsc::Sender<Result<Object, NoDance>>,
    cancel: Cancel,
}

impl Ask {
    async fn run(&self, heard: Heard, playing: Playing) -> Result<(), NoDance> {
        let dancing = dancing(&self.stage)?;
        let scouts = scouts(&self.stage);
        let title = self.track.get("title").map(velody_logic::py::value::str).unwrap_or_default();
        let file = until(&self.cancel, file_of(&dancing, &self.track)).await.map_err(Stop::from)??;
        if file.is_none() {
            let (places, track) = (Arc::clone(&dancing), self.track.clone());
            if let Some(why) = read(move || point::not_yet(&places.places, &track)).await? {
                sys::report(format_args!("{title}: its dance is not looked for: {why}"));
                return Ok(());
            }
            scouts.scout(&dancing, &self.track, false).map_err(unlearned)?;
        }
        let song = until(&self.cancel, heard).await.map_err(Stop::from)??;
        let beats = Value::Object(song.beats);
        match beats.get("beats") {
            Some(told) if velody_logic::py::value::truthy(told) => {}
            Some(_) => return Err(NoDance::Unlearned("nobody has heard its beats".to_owned())),
            None => return Err(NoDance::Stop(Stop::Failed("KeyError: 'beats'".into()))),
        }
        let song = Arc::new(study::Song::new(song.audio, &beats, &song.lines).map_err(unlearned)?);
        if let Some(file) = file {
            return self.show(&file, &song).await;
        }
        let learnings = Rc::clone(&self.stage.borrow().dance.learnings);
        let (mut member, work) = learnings.join(&dancing, &scouts, &self.track, Arc::clone(&song), playing).map_err(unlearned)?;
        if let Some(work) = work {
            // it is the stage's: it goes on when this one who waits leaves and another waits
            self.stage.borrow().tasks.spawn("point dance learning", |_own| async move {
                work.await;
                Ok(())
            });
        }
        loop {
            let news = tokio::select! {
                news = member.news.recv() => news,
                () = self.cancel.cancelled() => None,
                () = self.tell.closed() => None,
            };
            let Some(Some(file)) = news else { return Ok(()) };
            self.show(&file, &song).await?;
        }
    }

    /// The point of a kept dance, when it says something of this recording.
    async fn show(&self, file: &std::path::Path, song: &study::Song) -> Result<(), NoDance> {
        let id = self.track.get("id").and_then(Value::as_str);
        let point = point::performed(file, Arc::clone(&song.beats), Some(&song.audio), id);
        let point = until(&self.cancel, point).await.map_err(Stop::from)?.map_err(unlearned)?;
        if let Some(Value::Object(point)) = point {
            // one who has left hears nothing
            drop(self.tell.send(Ok(point)).await);
        }
        Ok(())
    }
}
