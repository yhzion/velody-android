//! S9, what is known of a song (`song_concept.py`). The course of it is in `concept/`, which asks the rest of the stage only
//! through `Outside` and `Darkroom`: here they are the finder (S18) and the directing (S10).
#![allow(dead_code, reason = "a performance (S6) asks for the concept and the course; whoever collects it takes this line away")]

mod draw;
mod house;
mod look_up;

use crate::finder::kit::Wrong;
use crate::finder::photos;
use crate::state::Stage;
use crate::{direction, models};
use serde_json::Value;
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use velody_logic::director::Object;
use velody_logic::sys;
use velody_out::model_choice;
use velody_out::music::fetch::{self, Songs};
use velody_pil::Mode;
use velody_pil::convert::convert;
use velody_serve::{Cancel, Stop};

pub(crate) use draw::Course;
pub(crate) use house::{Look, Sleeve};

use house::{Asked, Darkroom, Furnished, House, Outside, Picture, Trouble, joined};

/// `finder.arrived` waits so long for small pictures.
const ARRIVE_S: f64 = 1.6;

/// What `song_concept.py` keeps for the whole process.
#[derive(Default)]
pub(crate) struct Process {
    house: OnceCell<Rc<House>>,
}

fn house(stage: &Rc<RefCell<Stage>>) -> Rc<House> {
    let held = stage.borrow();
    Rc::clone(held.concepts.house.get_or_init(|| {
        let config = &held.config;
        let home = sys::home_dir();
        // the resident yt-dlp stays Python, as the gateway starts it
        let helper = vec!["/usr/bin/python3".into(), config.scripts.join("../music.py").into_os_string(), "helper".into()];
        let mut library = config.data.file_name().unwrap_or_default().to_owned();
        library.push("-library.sqlite3");
        House::new(Furnished {
            clock: held.clock.clone(),
            outside: Rc::new(Staged(Rc::downgrade(stage))),
            darkroom: Darkroom { opened, sheet: sheet_of, same },
            models: models::Models::new(held.models.clone(), held.clock.clone(), &config.chat_url),
            choice: model_choice::Models::new(model_choice::BASE_URL, config.models_file.clone()),
            songs: Arc::new(Songs::new(fetch::Config::new(home, helper))),
            library: config.data.with_file_name(library),
            kept: config.data.join("heard"),
        })
    }))
}

/// The hand of one play of `track`, whose dict the performance goes on filling.
pub(crate) fn new_look(stage: &Rc<RefCell<Stage>>, track: Rc<RefCell<Object>>, model: String, looks: Vec<String>) -> Rc<RefCell<Look>> {
    Look::new(&house(stage), track, model, looks)
}

/// What is written about the song goes before what the ear hears in it (`Look.genre`).
pub(crate) fn genre(look: &Rc<RefCell<Look>>) -> Result<String, Stop> {
    look.borrow().genre()
}

/// What the hands read (`Look.sheet`).
pub(crate) fn sheet(look: &Rc<RefCell<Look>>) -> Result<BTreeMap<String, String>, Stop> {
    look.borrow_mut().sheet()
}

/// He wants it otherwise. Whether that changes the hand.
pub(crate) fn restyle(look: &Rc<RefCell<Look>>, looks: Vec<String>) -> Result<bool, Stop> {
    look.borrow_mut().restyle(looks)
}

/// The file with the cover of a song that waits in the playlist (`coming_sleeve`).
#[cfg_attr(feature = "test-hooks", allow(dead_code, reason = "the judge's build asks no cover service"))]
pub(crate) fn coming_sleeve(stage: &Rc<RefCell<Stage>>, title: &str, artist: &str) -> Sleeve {
    house(stage).coming_sleeve(title, artist)
}

/// What the video of a song does in each scene, or none when there is no official one.
pub(crate) async fn course(stage: &Rc<RefCell<Stage>>, asked: Course, cancel: &Cancel) -> Result<Option<Object>, Stop> {
    let house = house(stage);
    let work = house.beside(draw::course(Rc::clone(&house), asked));
    Ok(joined(cancel, work).await??)
}

/// The finder and the directing of this stage; the stage holds the house, so the house holds it weakly.
struct Staged(Weak<RefCell<Stage>>);

impl Staged {
    fn stage(&self) -> Result<Rc<RefCell<Stage>>, Trouble> {
        self.0.upgrade().ok_or_else(|| Trouble::other("the stage is gone"))
    }
}

/// What the finder failed with. A file that is too large and a picture of too many pixels are a `ValueError` in Python,
/// everything else it fails with is an `OSError`.
fn found_wrong(stop: Stop) -> Trouble {
    match stop {
        Stop::Cancelled => Trouble::other("cancelled"),
        Stop::Failed(why) => {
            let os = !matches!(why.downcast_ref(), Some(Wrong::Large | Wrong::Raised(_)));
            Trouble { os, why: why.to_string() }
        }
    }
}

impl Outside for Staged {
    fn fetch(&self, url: String, patience_s: f64, limit: usize) -> Asked<Vec<u8>> {
        let stage = self.stage();
        Box::pin(async move { photos::fetch(&stage?, url, patience_s, limit, &Cancel::new()).await.map_err(found_wrong) })
    }

    fn small(&self, urls: Vec<String>) -> Asked<Vec<Option<velody_pil::Picture>>> {
        let stage = self.stage();
        Box::pin(async move {
            let stage = stage?;
            let coming = urls
                .into_iter()
                .map(|url| {
                    let stage = Rc::clone(&stage);
                    let one: photos::Coming = Box::pin(async move { photos::small(&stage, url, &Cancel::new()).await });
                    one
                })
                .collect();
            let here = photos::arrived(coming, ARRIVE_S).await;
            here.into_iter().map(|picture| picture.map(|picture| convert(&picture, Mode::RGB).map_err(Trouble::os)).transpose()).collect()
        })
    }

    fn web(&self, name: String, query: String) -> Asked<Vec<Value>> {
        let stage = self.stage();
        Box::pin(async move { photos::web(&stage?, name, query, &Cancel::new()).await.map_err(found_wrong) })
    }

    fn ask(&self, question: String, picture: Vec<u8>, patience_s: f64) -> Asked<Value> {
        let stage = self.stage();
        Box::pin(async move {
            let said = photos::ask(&stage?, question, Some(picture), patience_s, &Cancel::new()).await;
            said.map(Value::Object).map_err(found_wrong)
        })
    }

    fn choose_style(&self, genre: &str, song: &str, looks: &[String]) -> Result<String, Stop> {
        direction::choose_style(&self.stage()?, genre, song, looks)
    }

    fn genres_asked(&self) -> String {
        direction::genres_asked()
    }
}

fn opened(data: &[u8]) -> Result<velody_pil::Picture, Trouble> {
    photos::opened(data).map_err(found_wrong)?.into_rgb().map_err(Trouble::os)
}

/// `picture.convert("RGBA")` of each, as the finder looks at them.
fn finders(pictures: &[Picture]) -> Result<Vec<photos::Picture>, Trouble> {
    pictures.iter().map(|picture| convert(picture, Mode::RGBA).map_err(Trouble::os)).collect()
}

fn sheet_of(pictures: &[Picture], columns: u32, cell: u32) -> Result<Vec<u8>, Trouble> {
    photos::sheet(&finders(pictures)?, columns, cell).map_err(|why| found_wrong(why.into()))
}

fn same(pictures: &[Picture]) -> Box<dyn Fn(usize, usize) -> bool> {
    let pictures = finders(pictures).unwrap_or_default();
    Box::new(move |one, other| match (pictures.get(one), pictures.get(other)) {
        (Some(one), Some(other)) => photos::twins(one, other),
        _ => false,
    })
}
