//! S16 and S17, the look-up (`lookup.py`). What only reckons is in `velody-logic`. Here alone the look-up knows the stage: the
//! rest is taken in by the judge's door as it is.
#![allow(dead_code, reason = "some of it is asked by parts that are not collected here; whoever collects the last takes this away")]

pub(crate) mod house;
pub(crate) mod look;
pub(crate) mod sources;

#[cfg(test)]
mod guard_shape;

pub(crate) use crate::between::LookUp;
use crate::models;
use crate::models::Models;
use crate::painter::{self, Fault};
use crate::state::Stage;
use crate::{finder, maps};
use house::{Fail, Homes, House, Later, Others, Places, fail};
use serde_json::Value;
use std::cell::{OnceCell, RefCell};
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use velody_logic::lookup::Object;
use velody_serve::{Cancel, Stop};

/// Seconds a true photo may take to lose its background (`painter.CUT_S`); after that it is shown as it is.
const CUT_S: f64 = 4.0;

/// The one house of the look-up, built when it is first asked.
#[derive(Default)]
pub(crate) struct Process {
    house: OnceCell<Rc<House>>,
}

impl Homes for RefCell<Stage> {
    fn house(self: &Rc<Self>) -> Result<Rc<House>, Fail> {
        let stage = self.borrow();
        if let Some(house) = stage.lookup.house.get() {
            return Ok(Rc::clone(house));
        }
        let config = &stage.config;
        let at = Places {
            state: config.share.join("state.json"),
            work_log: config.share.join("context/context.db"),
            materials: config.materials.clone(),
            models_file: config.models_file.clone(),
            stage_url: config.stage_url.clone(),
            map_credit: maps::CREDIT,
        };
        let models = Models::new(stage.models.clone(), stage.clock.clone(), &config.chat_url);
        let house = House::new(stage.clock.clone(), models, Arc::default(), at, Box::new(Neighbours(Rc::downgrade(self))))?;
        Ok(Rc::clone(stage.lookup.house.get_or_init(|| house)))
    }
}

/// The parts of the stage that the look-up asks; the stage holds the house, so the house holds the stage weakly.
struct Neighbours(Weak<RefCell<Stage>>);

impl Neighbours {
    fn stage(&self) -> Result<Rc<RefCell<Stage>>, Fail> {
        self.0.upgrade().ok_or_else(|| fail("RuntimeError"))
    }
}

fn stopped(why: Stop) -> Fail {
    match why {
        Stop::Cancelled => fail("CancelledError"),
        Stop::Failed(why) => Fail::Other(why.to_string()),
    }
}

fn unpainted(why: Fault) -> Fail {
    match why {
        Fault::Person => Fail::Person,
        why @ (Fault::Service(_) | Fault::File(_) | Fault::Picture(_) | Fault::Late(_)) => Fail::Other(why.to_string()),
    }
}

impl Others for Neighbours {
    fn photos(&self, en: String, ko: String, free: bool, product: bool) -> Later<Result<Vec<Value>, Fail>> {
        let stage = self.stage();
        Box::pin(async move { finder::photos::photos(&stage?, en, ko, 3, free, product, &Cancel::new()).await.map_err(stopped) })
    }

    fn cut(&self, photo: String) -> Later<Result<String, Fail>> {
        let stage = self.stage();
        Box::pin(async move { painter::studio(&stage?).cut(&photo, CUT_S).await.map_err(unpainted) })
    }

    fn solid(&self, en: String, ko: String) -> Later<Result<Option<Object>, Fail>> {
        let stage = self.stage();
        Box::pin(async move { finder::solid::solid(&stage?, crate::simready::catalog(), en, ko, &Cancel::new()).await.map_err(stopped) })
    }

    fn order(&self, source: String) -> Later<Result<Option<String>, Fail>> {
        let stage = self.stage();
        Box::pin(async move {
            let stage = stage?;
            let (studio, finder) = (painter::studio(&stage), finder::photos::for_solids(&stage));
            let solids = stage.borrow().solids.clone();
            solids.order(&studio, &finder, &source).await.map_err(unpainted)
        })
    }

    fn making(&self, file: &Path) -> bool {
        self.stage().is_ok_and(|stage| stage.borrow().solids.job(file).is_some())
    }

    fn paint(&self, lat: Value, lon: Value, zoom: u32) -> Later<Result<String, Fail>> {
        let stage = self.stage();
        Box::pin(async move { maps::paint(&painter::studio(&stage?), &lat, &lon, zoom).await.map_err(unpainted) })
    }
}
