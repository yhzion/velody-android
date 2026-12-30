//! S10, direction by models: `song_space.py`, `choreo.py`, `taste.py`, `sing_along.py`, `song_stock.py`, `song_styles.py`,
//! `song_acting.py` and `postcard.py`. What only reckons is in `velody-logic`.

mod acting;
mod choreo;
mod kit;
mod postcard;
mod sing_along;
pub(crate) mod space;
mod stock;
mod styles;
mod taste;

use crate::between::{Described, Scenes};
use crate::config::Config;
use crate::models::{self, Models};
use crate::songs;
use crate::state::Stage;
use crate::{painter, surfaces};
use serde_json::Value;
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::mpsc;
use velody_logic::director::Object;
use velody_logic::song_space::{self, Plan, Scene, Told};
use velody_logic::sys;
use velody_serve::{Cancel, Parts, Stop, Task, until};
use velody_store::mount;
use velody_store::tiles::{self, Tiles};

use kit::{Kit, Later, Palate};

/// `song_styles._had`, and what else the direction by models keeps.
#[derive(Default)]
pub(crate) struct Process {
    kit: OnceCell<Rc<Kit>>,
}

/// `taste.palate`: the resident listener for how a recording sounds.
struct Listener(songs::Resident);

impl Palate for Listener {
    fn ask(&self, question: Object, cancel: Cancel) -> Later<Result<Option<Object>, Stop>> {
        let resident = self.0.clone();
        Box::pin(async move {
            let mut asking = resident.ask("styles", velody_logic::taste::PATIENCE_S, question, &cancel).await?;
            asking.next(&cancel).await
        })
    }
}

fn kit(stage: &Rc<RefCell<Stage>>) -> Rc<Kit> {
    let stage = stage.borrow();
    let made = || {
        let config = &stage.config;
        let models = Models::new(stage.models.clone(), stage.clock.clone(), &config.chat_url);
        let palate = match &config.native_palate {
            Some(worker) => songs::Resident::native_palate(worker, stage.clock.clone()),
            None => {
                let python = config.share.join("palate/venv/bin/python");
                songs::Resident::new(python, config.scripts.join("palate.py"), Vec::new(), stage.clock.clone())
            }
        };
        Rc::new(Kit::new(models, config.models_file.clone(), config.web.clone(), Rc::new(Listener(palate))))
    };
    Rc::clone(stage.direction.kit.get_or_init(made))
}

/// The dances for a kind of music (`choreo.by_rule`).
pub(crate) fn by_rule(_stage: &Rc<RefCell<Stage>>, track: &Object, sheet: Option<&BTreeMap<String, String>>) -> Result<Object, Stop> {
    Ok(velody_logic::choreo::by_rule(track, sheet)?)
}

/// The signature move of a song for which nobody has written one (`choreo.made`).
pub(crate) fn made(stage: &Rc<RefCell<Stage>>, track: &Object, plan: &Object) -> Result<Object, Stop> {
    Ok(kit(stage).repertoire()?.made(track, plan)?)
}

/// The choice of a model, or that of the rules (`choreo.plan`).
pub(crate) async fn plan(
    stage: &Rc<RefCell<Stage>>,
    track: Object,
    sections: Vec<Value>,
    text: BTreeMap<i64, String>,
    sheet: BTreeMap<String, String>,
    beats: Option<Value>,
    cancel: &Cancel,
) -> Result<Object, Stop> {
    let beats = beats.as_ref().and_then(Value::as_object);
    kit(stage).plan(&track, &sections, &text, &sheet, beats, cancel).await
}

/// `postcard.BRIEF`.
pub(crate) fn brief() -> &'static str {
    postcard::BRIEF
}

/// The landscape of a description, and its cues (`postcard.compose`).
pub(crate) fn compose(stage: &Rc<RefCell<Stage>>, description: &str, night: bool) -> Result<(String, Vec<String>), Stop> {
    let studio = painter::studio(stage);
    postcard::compose(description, night, |prompt, side| studio.endless(prompt, side))
}

/// Where she wants him to sing along (`sing_along.choose`).
pub(crate) async fn choose_moment(
    stage: &Rc<RefCell<Stage>>,
    track: Object,
    lines: Vec<Value>,
    beats: Value,
    sheet: BTreeMap<String, String>,
    cancel: &Cancel,
) -> Result<Option<Value>, Stop> {
    kit(stage).choose_moment(&track, lines, beats, &sheet, cancel).await
}

/// `song_acting.feelings`, for the system prompt.
pub(crate) fn feelings(stage: &Rc<RefCell<Stage>>) -> Result<String, Stop> {
    kit(stage).feelings()
}

/// The journey of a song with its scenes, and then again (`song_space.described`).
pub(crate) fn described(stage: &Rc<RefCell<Stage>>, asked: Described, cancel: &Cancel) -> Parts<Scenes> {
    let (tell, parts) = mpsc::channel(1);
    let stage = stage.borrow();
    let models = Models::new(stage.models.clone(), stage.clock.clone(), &stage.config.chat_url);
    let tiles = Arc::new(tile_index(&stage.config));
    let catalogue: space::Catalogue = Rc::new(move |story| {
        let tiles = Arc::clone(&tiles);
        Box::pin(async move { Ok(sys::blocking(move || tiles.catalogue(&story)).await?) })
    });
    let desk = space::Desk { clock: stage.clock.clone(), ask: space::writer(models), catalogue };
    let cancel = cancel.clone();
    stage.tasks.spawn("described", |over| async move {
        Box::pin(until(&over, space::course(desk, asked, tell, cancel))).await?;
        Ok(())
    });
    parts
}

/// The index of the textures (`tile_index.py`).
fn tile_index(config: &Config) -> Tiles {
    let shared = config.nas.as_ref().map(|share| {
        let nas = mount::Nas { point: share.point.clone(), source: share.source.clone(), table: "/proc/self/mountinfo".into() };
        let folder = config.tiles.clone();
        Box::new(move || mount::textures(&folder, Some(&nas))) as tiles::Shared
    });
    Tiles::new(config.data.join("tiles/index.db"), config.web.join("tiles"), config.tiles.clone(), shared)
}

impl surfaces::Index for Tiles {
    fn remember(&self, name: &str, tile: &std::path::Path) {
        Tiles::remember(self, name, tile);
    }
}

/// The scenes of a song, linked (`song_space.chain`), each with the surfaces it wears.
pub(crate) fn chain(stage: &Rc<RefCell<Stage>>, kept: Vec<Plan>, coming: Vec<(Scene, Told, Plan)>) -> Result<Vec<Plan>, Stop> {
    let studio = painter::studio(stage);
    let index: Arc<dyn surfaces::Index> = Arc::new(tile_index(&stage.borrow().config));
    song_space::chain(kept, coming, |scene| Ok(surfaces::dress(&studio, &index, scene)?))
}

/// The taste of a track: soon from a part of it, then from the whole (`taste.of`). `track` gives it as it is now: its
/// words may come while it is heard.
pub(crate) fn taste_of(
    stage: &Rc<RefCell<Stage>>,
    track: Box<dyn Fn() -> Object>,
    beats: Pin<Box<dyn Future<Output = Object>>>,
    singing: Option<Task>,
    cancel: &Cancel,
) -> Parts<Object> {
    kit(stage).taste_of(track, beats, singing, cancel)
}

/// The style of a play (`song_styles.choose`).
pub(crate) fn choose_style(stage: &Rc<RefCell<Stage>>, genre: &str, song: &str, looks: &[String]) -> Result<String, Stop> {
    kit(stage).choose_style(genre, song, looks)
}

/// The genres and what is meant by them, as the prompt of a sheet names them (`GENRES`, `MEANT`).
pub(crate) fn genres_asked() -> String {
    velody_logic::song_styles::genres_asked()
}
