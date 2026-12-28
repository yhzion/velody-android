//! What the direction by models needs of the stage, in one place, so that the judge can hand in its own.

use super::models::{Models, Request};
use serde_json::Value;
use std::cell::{OnceCell, RefCell};
use std::fs;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use velody_logic::choreo::Repertoire;
use velody_logic::director::Object;
use velody_logic::sys;
use velody_out::model_choice;
use velody_serve::{Cancel, Chance, Stop, TaskSet};

pub(crate) type Later<T> = Pin<Box<dyn Future<Output = T>>>;

/// `taste.palate`: who hears what a recording sounds like.
pub(crate) trait Palate {
    /// Asks it once and gives its first answer; none when it ends without one.
    fn ask(&self, question: Object, cancel: Cancel) -> Later<Result<Option<Object>, Stop>>;
}

pub(crate) struct Kit {
    pub models: Models,
    /// Where the boss's choice of models stands (`model_choice.PATH`), read each time it is needed.
    chooser: model_choice::Models,
    /// The page's files.
    pub web: PathBuf,
    pub palate: Rc<dyn Palate>,
    pub chance: Chance,
    /// `song_styles._had`.
    pub had: RefCell<Vec<(String, &'static str)>>,
    /// `choreo.repertoire` and `song_acting.feelings`, kept once they could be read.
    repertoire: OnceCell<Rc<Repertoire>>,
    pub feelings: OnceCell<String>,
    /// Where the producers of the parts live.
    pub tasks: TaskSet,
}

impl Kit {
    pub(crate) fn new(models: Models, choice: PathBuf, web: PathBuf, palate: Rc<dyn Palate>) -> Self {
        Self {
            models,
            chooser: model_choice::Models::new(model_choice::BASE_URL, choice),
            web,
            palate,
            chance: Chance::Random,
            had: RefCell::default(),
            repertoire: OnceCell::new(),
            feelings: OnceCell::new(),
            tasks: TaskSet::new(&Cancel::new(), sys::report),
        }
    }

    /// The chosen model for a part, then those that stand in for it (`model_choice.pool`).
    pub(crate) fn pool(&self, role: &str) -> Result<Vec<String>, Stop> {
        Ok(self.chooser.pool(role)?)
    }

    /// Every dance with its moves, of the page's files.
    pub(crate) fn repertoire(&self) -> Result<Rc<Repertoire>, Stop> {
        if let Some(known) = self.repertoire.get() {
            return Ok(Rc::clone(known));
        }
        let read = |name| fs::read_to_string(self.web.join("dance").join(name));
        let known = Rc::new(Repertoire::new(&read("dances.json")?, &read("recorded.json")?)?);
        Ok(Rc::clone(self.repertoire.get_or_init(|| known)))
    }

    /// One call of one model, with no thought before its first word: what it has said when it ends, fails or `seconds`
    /// are over (the callers of `models.stream_model` under `asyncio.wait_for`). `about` is the song.
    pub(crate) async fn said(
        &self,
        about: &str,
        model: &str,
        (system, asked, max_tokens): (&str, &str, u32),
        seconds: f64,
        cancel: &Cancel,
    ) -> Result<String, Stop> {
        let began = self.models.clock.mono();
        let request = Request { model, system, user: Value::from(asked), max_tokens, effort: Some("none"), hurried: false };
        let (said, failed) = self.models.within(request, seconds, cancel).await?;
        if let Some(why) = failed {
            let took = self.models.clock.mono() - began;
            let why: String = why.to_string().chars().take(160).collect();
            sys::report(format_args!("{about}: {model} was stopped after {took:.1}s: {why}"));
        }
        Ok(said)
    }
}

/// `track.get("title")`, as a log line says it.
pub(crate) fn title(track: &Object) -> String {
    track.get("title").map_or_else(|| "None".to_owned(), velody_logic::py::value::str)
}
