//! S11, what is ready before he asks (`foresight.py`). The sky, the moment, which world fits a screen and what was learned
//! are the rules' (`velody_logic::foresight`). Here are the one store and its file, what is asked of the web, the files and the
//! models, and her quiet life: it prepares ahead and stands aside while he is answered.

#[cfg(test)]
pub(crate) mod course;

use crate::answer::{Answer, Stream};
use crate::between::{Answering, NewStream, Rooms, Screen};
use crate::lookup::house::Homes;
use crate::lookup::sources;
use crate::models::{Models, Request};
use crate::painter::{self, Painting};
use crate::state::Stage;
use crate::{direction, streams};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell, RefMut};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use tokio::sync::oneshot;
use velody_logic::answer::reader::{Json, raw_decode};
use velody_logic::director::Object;
use velody_logic::foresight::{self as rules, Fault, Prepared, World};
use velody_logic::py::date::{DateTime, Offset};
use velody_logic::py::re::{Flags, Re};
use velody_logic::py::{num, text, value};
use velody_logic::streams::{AHEAD, HANDS};
use velody_logic::{cues, lookup, sys};
use velody_out::model_choice;
use velody_out::net::{self, Decode, Headers, HttpReq};
use velody_serve::{Cancel, Clock, Stop, TaskSet, Turnstile, until};

/// So long the sky is taken as it was looked at.
pub(crate) const SKY_INTERVAL: f64 = 7.0 * 60.0;
const MINUTE: f64 = 60.0;
const DAY: f64 = 86400.0;
/// A world is renewed after this long even if the sky has not changed.
const WORLD_LASTS: f64 = 40.0 * MINUTE;
const WORLD_GAP: f64 = SKY_INTERVAL;
const READY_AT_ONCE: usize = 3;
/// Seconds the judge may take before the question is simply answered anew.
const PATIENCE_S: f64 = 2.5;
/// An answer is prepared when about one in seven like it gets used.
const WORTH: f64 = 0.15;
/// Seoul is this far ahead of UTC.
const KST: f64 = 9.0 * 3600.0;
const AGENT: &str = "velody/1.1 (https://github.com/yhzion/velody-android; personal assistant)";
const FORESEE: &str = include_str!("foresight/foresee.txt");
const SAME: &str = include_str!("foresight/same.txt");
const VERDICT: &str = include_str!("foresight/verdict.txt");

pub(crate) type Later<T> = Pin<Box<dyn Future<Output = T>>>;

/// A kind of Python's errors, as it goes up to whoever asked.
pub(crate) fn raised(kind: &'static str) -> Stop {
    Stop::Failed(kind.into())
}

fn wrong(fault: Fault) -> Stop {
    raised(fault.0)
}

/// Python's `to_thread`: the work goes on when whoever waits for it no longer does. What it comes to is heard on the other end.
pub(crate) fn thread<T: 'static>(set: &TaskSet, work: impl Future<Output = T> + 'static) -> oneshot::Receiver<T> {
    let (tell, told) = oneshot::channel();
    set.spawn("thread", |_| async move {
        // Nobody may be left to take it.
        drop(tell.send(work.await));
        Ok(())
    });
    told
}

async fn behind<T: 'static>(set: &TaskSet, cancel: &Cancel, work: impl Future<Output = T> + 'static) -> Result<T, Stop> {
    until(cancel, thread(set, work)).await?.map_err(|_gone| raised("the thread is gone"))
}

/// Why a fact was not had.
pub(crate) enum Unseen {
    /// Its source is away, or said something odd: the old one may still do.
    Away(&'static str),
    /// What Python lets through.
    Raised(Stop),
}

/// What is run in the background: the landscape's stream, or an answer prepared ahead.
#[derive(Clone)]
pub(crate) enum Drawing {
    Stream(Rc<RefCell<Stream>>),
    Answer(Rc<RefCell<Answer>>),
}

impl Drawing {
    fn ahead(&self) {
        match self {
            Self::Stream(stream) => stream.borrow_mut().rules.rank = AHEAD,
            Self::Answer(answer) => answer.borrow_mut().rules.stream.rank = AHEAD,
        }
    }

    fn stop(&self) -> Cancel {
        match self {
            Self::Stream(stream) => stream.borrow().out.stop.clone(),
            Self::Answer(answer) => answer.borrow().out.stop.clone(),
        }
    }

    fn failed(&self) -> bool {
        let failed = |error: &Option<String>| error.as_ref().is_some_and(|why| !why.is_empty());
        match self {
            Self::Stream(stream) => failed(&stream.borrow().out.error),
            Self::Answer(answer) => failed(&answer.borrow().out.error),
        }
    }
}

/// What foresight asks of the outside and of the other slices; a judge plays it.
pub(crate) trait Outside {
    /// `_get`.
    fn get(&self, url: String) -> Later<Result<Vec<u8>, Unseen>>;
    /// `_history`: what the gateway remembers of him.
    fn history(&self, memory: PathBuf) -> Later<Result<Object, Stop>>;
    /// The sky the Korean weather service has there now, in its words; none abroad or without it.
    fn korean_sky(&self, stage: &Rc<RefCell<Stage>>, lat: f64, lon: f64) -> Later<Option<String>>;
    fn models(&self, stage: &Rc<RefCell<Stage>>) -> Models;
    /// `model_choice.chosen("fast")`.
    fn fast(&self) -> Result<String, Stop>;
    fn stream(&self, stage: &Rc<RefCell<Stage>>, new: NewStream) -> Result<Rc<RefCell<Stream>>, Stop>;
    fn draw(&self, stage: &Rc<RefCell<Stage>>, drawing: Drawing, cancel: Cancel) -> Later<Result<(), Stop>>;
    fn brief(&self) -> String;
    fn compose(&self, stage: &Rc<RefCell<Stage>>, description: &str, night: bool) -> Result<(String, Vec<String>), Stop>;
    /// The painting of a material, if it is being made.
    fn job(&self, stage: &Rc<RefCell<Stage>>, file: &Path) -> Option<Painting>;
}

struct Real;

impl Outside for Real {
    fn get(&self, url: String) -> Later<Result<Vec<u8>, Unseen>> {
        Box::pin(async move {
            let mut headers = Headers::default();
            headers.set("User-Agent", AGENT);
            let request =
                HttpReq { url: url.into(), headers, timeout_s: 10.0, decode: Decode::Raw, error_body: false, ..HttpReq::default() };
            net::http_bytes(request).await.map_err(|why| {
                // `IncompleteRead` is no `OSError`: it goes through.
                if why.body_cut() { Unseen::Raised(raised("IncompleteRead")) } else { Unseen::Away(why.kind()) }
            })
        })
    }

    fn history(&self, memory: PathBuf) -> Later<Result<Object, Stop>> {
        Box::pin(async move { sys::blocking(move || history(&memory)).await.map_err(|_gone| raised("the thread is gone"))? })
    }

    fn korean_sky(&self, stage: &Rc<RefCell<Stage>>, lat: f64, lon: f64) -> Later<Option<String>> {
        // the look-up's own, so that what is drawn and what he is told are one sky
        let house = stage.house();
        Box::pin(async move {
            let found = match house {
                Ok(house) => sources::sky(&house, &lat.into(), &lon.into()).await,
                Err(why) => Err(why),
            };
            match found {
                Ok(sky) if sky.get("source").is_some_and(|source| source != "Open-Meteo") => {
                    sky.get("now").and_then(|now| now.get("sky")).and_then(Value::as_str).map(str::to_owned)
                }
                Ok(_) => None,
                Err(why) => {
                    sys::report(format_args!("foresight: no Korean sky: {why}"));
                    None
                }
            }
        })
    }

    fn models(&self, stage: &Rc<RefCell<Stage>>) -> Models {
        let stage = stage.borrow();
        Models::new(stage.models.clone(), stage.clock.clone(), &stage.config.chat_url)
    }

    fn fast(&self) -> Result<String, Stop> {
        Ok(chooser().chosen("fast")?)
    }

    fn stream(&self, stage: &Rc<RefCell<Stage>>, new: NewStream) -> Result<Rc<RefCell<Stream>>, Stop> {
        streams::new_stream(stage, new)
    }

    fn draw(&self, stage: &Rc<RefCell<Stage>>, drawing: Drawing, cancel: Cancel) -> Later<Result<(), Stop>> {
        let stage = Rc::clone(stage);
        Box::pin(async move {
            match drawing {
                Drawing::Stream(stream) => streams::run_stream(&stage, &stream, &cancel).await,
                Drawing::Answer(answer) => streams::run(&stage, &answer, &cancel).await,
            }
        })
    }

    fn brief(&self) -> String {
        direction::brief().to_owned()
    }

    fn compose(&self, stage: &Rc<RefCell<Stage>>, description: &str, night: bool) -> Result<(String, Vec<String>), Stop> {
        direction::compose(stage, description, night)
    }

    fn job(&self, stage: &Rc<RefCell<Stage>>, file: &Path) -> Option<Painting> {
        painter::studio(stage).job(file)
    }
}

/// `model_choice.PATH`: what he has chosen, read each time it is needed.
pub(crate) fn chooser() -> model_choice::Models {
    model_choice::Models::new(model_choice::BASE_URL, sys::home_dir().join(".config/velody/models.json"))
}

fn history(memory: &Path) -> Result<Object, Stop> {
    if !memory.is_file() {
        return Ok(Map::new());
    }
    let remembered = velody_store::history::read(memory, 90)?;
    let mut requests = Vec::with_capacity(remembered.said.len());
    for (ts, said) in remembered.said.iter().rev() {
        requests.push(Value::String(told(ts, said)?));
    }
    let mut out = Map::new();
    out.insert("requests".into(), Value::Array(requests));
    out.insert("known".into(), Value::Array(remembered.known));
    Ok(out)
}

/// `_said`
fn told(ts: &Value, words: &Value) -> Result<String, Stop> {
    let (Some(ts), Some(words)) = (value::number(ts), words.as_str()) else { return Err(raised("TypeError")) };
    rules::said(ts, words).map_err(wrong)
}

/// `asyncio.Event`: `set` wakes all who wait, even if it is cleared again before they run.
#[derive(Default)]
struct Event {
    set: Cell<bool>,
    waiting: RefCell<Vec<oneshot::Sender<()>>>,
}

impl Event {
    fn set(&self) {
        self.set.set(true);
        for one in self.waiting.borrow_mut().drain(..) {
            // Nobody may be left to hear it.
            let _unheard = one.send(());
        }
    }

    fn clear(&self) {
        self.set.set(false);
    }

    async fn wait(&self) {
        if self.set.get() {
            return;
        }
        let (wake, woken) = oneshot::channel();
        {
            let mut waiting = self.waiting.borrow_mut();
            waiting.retain(|one| !one.is_closed());
            waiting.push(wake);
        }
        // The sender is kept until `set`, so this ends only with it.
        drop(woken.await);
    }
}

/// `foresight.Store`, without what is waited on.
struct Store {
    path: PathBuf,
    rules: rules::Store<Rc<RefCell<Answer>>>,
    /// name -> [until, value]
    kept: Object,
    foreseen: f64,
    /// When a world last came out wrong; the next try can wait.
    spoiled: f64,
    /// The name of the place he is in.
    here: String,
    drawing: Option<Drawing>,
}

struct Shared {
    store: RefCell<Option<Store>>,
    answers: Cell<usize>,
    /// Set while nothing is done for him.
    free: Event,
    changed: Event,
    /// Somebody has just begun to look.
    seen: Event,
    /// One thing is prepared at a time.
    work: Turnstile,
    sky_lock: Turnstile,
    behind: TaskSet,
    #[cfg(test)]
    outside: RefCell<Option<Rc<dyn Outside>>>,
}

impl Default for Shared {
    fn default() -> Self {
        let free = Event::default();
        free.set();
        Self {
            store: RefCell::default(),
            answers: Cell::default(),
            free,
            changed: Event::default(),
            seen: Event::default(),
            work: Turnstile::default(),
            sky_lock: Turnstile::default(),
            behind: TaskSet::new(&Cancel::new(), sys::report),
            #[cfg(test)]
            outside: RefCell::default(),
        }
    }
}

impl Shared {
    fn outside(&self) -> Rc<dyn Outside> {
        #[cfg(test)]
        if let Some(played) = self.outside.borrow().clone() {
            return played;
        }
        Rc::new(Real)
    }

    fn store(&self) -> Result<RefMut<'_, Store>, Stop> {
        RefMut::filter_map(self.store.borrow_mut(), Option::as_mut).map_err(|_closed| raised("the store is not open"))
    }
}

/// `director.store()`: the one `foresight.Store`.
#[derive(Default)]
pub(crate) struct Process {
    shared: Rc<Shared>,
}

impl Process {
    #[cfg(test)]
    pub(crate) fn play(&self, outside: Rc<dyn Outside>) {
        *self.shared.outside.borrow_mut() = Some(outside);
    }
}

/// The store, read from its file when it is first asked for.
fn opened(stage: &Rc<RefCell<Stage>>) -> Result<(Rc<Shared>, Clock), Stop> {
    let (shared, clock, config) = {
        let stage = stage.borrow();
        (Rc::clone(&stage.foresight.shared), stage.clock.clone(), Arc::clone(&stage.config))
    };
    let closed = shared.store.borrow().is_none();
    if closed {
        let store = Store::load(config.data.join("foresight.json"), clock.wall())?;
        *shared.store.borrow_mut() = Some(store);
    }
    Ok((shared, clock))
}

/// One of the store's records as `**fields` would make it: no field too many, none that has to be there too few.
fn record<T: DeserializeOwned>(found: Value, needed: &[&str], may: &[&str]) -> Result<T, Stop> {
    let Value::Object(fields) = &found else { return Err(raised("TypeError")) };
    let fits = needed.iter().all(|name| fields.contains_key(*name))
        && fields.keys().all(|name| needed.contains(&name.as_str()) || may.contains(&name.as_str()));
    if !fits {
        return Err(raised("TypeError"));
    }
    Ok(serde_json::from_value(found)?)
}

impl Store {
    fn load(path: PathBuf, now: f64) -> Result<Self, Stop> {
        let saved: Value = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)?,
            Err(why) if why.kind() == io::ErrorKind::NotFound => json!({}),
            Err(why) => return Err(why.into()),
        };
        let Value::Object(mut saved) = saved else { return Err(raised("AttributeError")) };
        let mut rules: rules::Store<Rc<RefCell<Answer>>> = rules::Store::default();
        if let Some(worlds) = saved.remove("worlds") {
            let Value::Array(worlds) = worlds else { return Err(raised("TypeError")) };
            for world in worlds {
                rules.worlds.push(record(world, &["kind", "about", "shape", "made", "cues"], &["region"])?);
            }
        }
        if let Some(wishes) = saved.remove("wishes") {
            let Value::Object(wishes) = wishes else { return Err(raised("AttributeError")) };
            for (name, mut wish) in wishes {
                if let Value::Object(fields) = &mut wish {
                    fields.entry("at").or_insert_with(|| json!(now));
                }
                rules.wishes.push((name, record(wish, &["ask"], &["made", "used", "hoped", "at"])?));
            }
        }
        if let Some(asked) = saved.remove("asked") {
            let Value::Array(asked) = asked else { return Err(raised("TypeError")) };
            rules.asked = asked;
        }
        let kept = match saved.remove("kept") {
            None => Map::new(),
            Some(Value::Object(kept)) => kept,
            Some(_) => return Err(raised("AttributeError")),
        };
        Ok(Self { path, rules, kept, foreseen: 0.0, spoiled: 0.0, here: String::new(), drawing: None })
    }

    fn save(&self) {
        let worlds: Vec<Value> = self.rules.worlds.iter().filter_map(|world| serde_json::to_value(world).ok()).collect();
        let wishes: Object =
            self.rules.wishes.iter().filter_map(|(name, wish)| Some((name.clone(), serde_json::to_value(wish).ok()?))).collect();
        let kept: Object = self
            .kept
            .iter()
            .filter(|(name, _)| !name.starts_with("sky ") && !name.starts_with("weather "))
            .map(|(name, held)| (name.clone(), held.clone()))
            .collect();
        let all = json!({"worlds": worlds, "wishes": wishes, "asked": self.rules.asked, "kept": kept});
        // No room on the disk: he still gets his answer.
        if let Err(why) = sys::replace_file_unsynced(&self.path, 0o666, num::json_dumps(&all, false, false, false).as_bytes()) {
            tracing::warn!(target: "foresight", "not saved: {why}");
        }
    }

    /// Answers whose facts are old, or were true somewhere else, go.
    fn tidy(&mut self, location: Option<&Value>, now: f64) -> Result<(), Stop> {
        let had = self.rules.ready.len();
        let done = self.rules.tidy(location.and_then(Value::as_object), now);
        if self.rules.ready.len() < had {
            self.save();
        }
        done.map_err(wrong)
    }

    fn place_of(&self, answer: &Rc<RefCell<Answer>>) -> Option<usize> {
        self.rules.ready.iter().position(|ready| Rc::ptr_eq(&ready.stream, answer))
    }
}

/// The neighbourhood's name: nothing for no location, Seoul's for one that cannot be read.
fn region(location: Option<&Value>) -> Result<String, Stop> {
    let Some(location) = location.filter(|location| value::truthy(location)) else { return Ok(String::new()) };
    match location.as_object() {
        Some(location) => rules::region(Some(location)),
        None => rules::region(Some(&Map::from_iter([(String::new(), Value::Null)]))),
    }
    .map_err(wrong)
}

/// Where the phone is, or was when it last said so (`lookup.whereabouts`, to two places).
fn whereabouts(location: &Value) -> Result<(f64, f64), Stop> {
    let location = if let Value::Object(location) = location {
        Some(location)
    } else if value::truthy(location) {
        return Err(raised("TypeError"));
    } else {
        None
    };
    let saved = || {
        let state =
            fs::read_to_string(sys::home_dir().join(".local/share/velody/state.json")).map_err(|_gone| lookup::Error::MissingState)?;
        let state: Value = serde_json::from_str(&state).map_err(|_odd| lookup::Error::Value)?;
        Ok(state.get("location").and_then(Value::as_object).cloned())
    };
    lookup::whereabouts(location, 2, saved).map_err(|why| raised(why.name()))
}

/// A fact that is looked up again only when it is old. When its source is away, one that lasts for days is still good.
async fn keep(
    shared: &Shared,
    clock: &Clock,
    name: String,
    lasts: f64,
    fetch: Later<Result<Value, Unseen>>,
    cancel: &Cancel,
) -> Result<Value, Stop> {
    let (held_until, held) = match shared.store()?.kept.get(&name) {
        None => (0.0, Value::Null),
        Some(Value::Array(pair)) => match pair.as_slice() {
            [held_until, held] => (value::number(held_until).ok_or_else(|| raised("TypeError"))?, held.clone()),
            _ => return Err(raised("ValueError")),
        },
        Some(_) => return Err(raised("TypeError")),
    };
    let now = clock.wall();
    if now <= held_until {
        return Ok(held);
    }
    let (found, held_until) = match behind(&shared.behind, cancel, fetch).await? {
        Ok(found) => (found, now + lasts),
        Err(Unseen::Raised(why)) => return Err(why),
        Err(Unseen::Away(kind)) => {
            let what = name.split_whitespace().next().unwrap_or_default();
            tracing::warn!(target: "foresight", "{what} unavailable: {kind}");
            (if lasts >= DAY { held } else { Value::Null }, now + lasts.min(10.0 * MINUTE))
        }
    };
    let mut store = shared.store()?;
    let until_of = |held: &Value| held.get(0).and_then(value::number);
    if store.kept.values().any(|held| until_of(held).is_none()) {
        return Err(raised("TypeError"));
    }
    store.kept.retain(|_, held| until_of(held).is_some_and(|until| until > now - 30.0 * DAY));
    store.kept.insert(name, json!([held_until, found]));
    Ok(found)
}

fn read_json(raw: &[u8]) -> Result<Value, Unseen> {
    serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw)).map_err(|_odd| Unseen::Away("JSONDecodeError"))
}

/// `value[name]` of Python on what JSON gave.
fn item<'a>(of: &'a Value, name: &str) -> Result<&'a Value, Unseen> {
    let Value::Object(fields) = of else { return Err(Unseen::Away("TypeError")) };
    fields.get(name).ok_or(Unseen::Away("KeyError"))
}

/// `_weather`
fn weather(outside: &dyn Outside, lat: f64, lon: f64) -> Later<Result<Value, Unseen>> {
    let names = "temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,cloud_cover,precipitation,snow_depth,\
                 wind_speed_10m,wind_gusts_10m,wind_direction_10m,visibility";
    let raw = outside.get(format!(
        "https://api.open-meteo.com/v1/forecast?latitude={}&longitude={}&current={names}&wind_speed_unit=ms&timezone=auto&daily=sunrise,sunset&forecast_days=1&timeformat=unixtime",
        num::float_str(lat),
        num::float_str(lon)
    ));
    Box::pin(async move {
        let now = read_json(&raw.await?)?;
        let odd = || Unseen::Raised(raised("AttributeError"));
        let Value::Object(given) = item(&now, "current")? else { return Err(odd()) };
        let mut current: Object = given
            .iter()
            .filter(|(name, value)| !matches!(name.as_str(), "time" | "interval") && !value.is_null())
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        if !matches!(current.get("weather_code"), Some(Value::Number(_) | Value::Bool(_))) {
            return Err(Unseen::Away("ValueError"));
        }
        for key in ["sunrise", "sunset"] {
            let daily = match now.get("daily") {
                None => &Value::Null,
                Some(Value::Object(daily)) => daily.get(key).unwrap_or(&Value::Null),
                Some(_) => return Err(odd()),
            };
            let first = match daily {
                _ if !value::truthy(daily) => Value::Null,
                Value::Array(list) => list.first().cloned().unwrap_or_default(),
                Value::String(words) => words.chars().next().map(|c| c.to_string().into()).unwrap_or_default(),
                Value::Object(_) => return Err(Unseen::Away("KeyError")),
                Value::Null | Value::Bool(_) | Value::Number(_) => return Err(Unseen::Away("TypeError")),
            };
            current.insert(key.into(), first);
        }
        current.insert("offset".into(), now.get("utc_offset_seconds").cloned().unwrap_or_else(|| json!(0)));
        Ok(Value::Object(current))
    })
}

/// `_place`: the names of where he is.
fn place(outside: &dyn Outside, lat: f64, lon: f64) -> Later<Result<Value, Unseen>> {
    let raw = outside.get(format!(
        "https://nominatim.openstreetmap.org/reverse?lat={}&lon={}&format=jsonv2&zoom=14&accept-language=ko",
        num::float_str(lat),
        num::float_str(lon)
    ));
    Box::pin(async move {
        let found = read_json(&raw.await?)?;
        let address = item(&found, "address")?;
        let mut names: Vec<&str> = Vec::new();
        for key in ["province", "state", "city", "county", "town", "borough", "village"] {
            let there = match address {
                Value::Object(fields) => fields.contains_key(key),
                Value::Array(list) => list.iter().any(|one| one == key),
                Value::String(words) => words.contains(key),
                Value::Null | Value::Bool(_) | Value::Number(_) => return Err(Unseen::Away("TypeError")),
            };
            if there {
                let name = item(address, key)?.as_str().ok_or(Unseen::Away("TypeError"))?;
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        Ok(Value::String(names.join(" ")))
    })
}

/// `_days`: Korea's holidays and observances, with the substitute days, from the public calendar.
fn days(outside: &dyn Outside) -> Later<Result<Value, Unseen>> {
    static EVENT: LazyLock<Option<Re>> =
        LazyLock::new(|| Re::new(r"BEGIN:VEVENT.*?DTSTART;VALUE=DATE:(\d{4})(\d\d)(\d\d).*?SUMMARY:([^\r\n]+)", Flags::DOTALL).ok());
    let raw = outside.get(
        "https://calendar.google.com/calendar/ical/ko.south_korea%23holiday%40group.v.calendar.google.com/public/basic.ics".to_owned(),
    );
    Box::pin(async move {
        let raw = raw.await?;
        let calendar = std::str::from_utf8(&raw).map_err(|_odd| Unseen::Away("UnicodeDecodeError"))?;
        let broken = || Unseen::Raised(raised("the calendar's pattern"));
        let mut found = Vec::new();
        for event in EVENT.as_ref().ok_or_else(broken)?.finditer(calendar).map_err(|_why| broken())? {
            let part = |n| event.group(n).unwrap_or_default();
            found.push((format!("{}-{}-{}", part(1), part(2), part(3)), part(4).to_owned()));
        }
        found.sort();
        Ok(found.into_iter().map(|(day, name)| json!([day, name])).collect())
    })
}

/// The pairs of `days` as `describe` takes them.
fn dated(days: &Value) -> Result<Vec<(String, String)>, Stop> {
    if !value::truthy(days) {
        return Ok(Vec::new());
    }
    let Value::Array(days) = days else { return Err(raised("ValueError")) };
    days.iter()
        .map(|pair| match pair.as_array().map(Vec::as_slice) {
            Some([Value::String(day), Value::String(name)]) => Ok((day.clone(), name.clone())),
            _ => Err(raised("ValueError")),
        })
        .collect()
}

/// Above this Open-Meteo's rain is taken at its word.
const MAY_SNOW_C: f64 = 6.0;
/// WMO's code for snow.
const SNOW: u8 = 73;

/// `_weather`, with what the Korean weather service has to say about rain in the cold: he is told the weather from it.
fn seen_sky(stage: &Rc<RefCell<Stage>>, outside: Rc<dyn Outside>, lat: f64, lon: f64) -> Later<Result<Value, Unseen>> {
    let fetch = weather(outside.as_ref(), lat, lon);
    let stage = Rc::clone(stage);
    Box::pin(async move {
        let mut found = fetch.await?;
        let Value::Object(current) = &mut found else { return Ok(found) };
        let cold = current.get("temperature_2m").and_then(value::number).is_some_and(|degrees| degrees <= MAY_SNOW_C);
        if cold
            && matches!(rules::effect(current), Ok("rain" | "shower" | "squall" | "thunder"))
            && outside.korean_sky(&stage, lat, lon).await.is_some_and(|sky| sky.contains('눈'))
        {
            current.insert("weather_code".into(), SNOW.into());
        }
        Ok(found)
    })
}

/// The weather where the phone says it is, looked at most every seven minutes.
pub(crate) async fn forecast(stage: &Rc<RefCell<Stage>>, location: Value, cancel: &Cancel) -> Result<Object, Stop> {
    let (shared, clock) = opened(stage)?;
    let (lat, lon) = whereabouts(&location)?;
    let _turn = until(cancel, shared.sky_lock.enter()).await?;
    let name = format!("sky {}", region(Some(&location))?);
    let fetch = seen_sky(stage, shared.outside(), lat, lon);
    let weather = keep(&shared, &clock, name, SKY_INTERVAL, fetch, cancel).await?;
    if let Value::Object(weather) = weather {
        Ok(weather)
    } else if value::truthy(&weather) {
        Err(raised("TypeError"))
    } else {
        Ok(Map::new())
    }
}

/// What is true right now, where he is.
async fn moment(
    stage: &Rc<RefCell<Stage>>,
    shared: &Shared,
    clock: &Clock,
    location: Option<&Value>,
    cancel: &Cancel,
) -> Result<Object, Stop> {
    let (lat, lon) = rules::here(location.and_then(Value::as_object)).map_err(wrong)?;
    let location = location.filter(|location| value::truthy(location));
    let weather = match location {
        Some(location) => forecast(stage, location.clone(), cancel).await?,
        None => Map::new(),
    };
    let outside = shared.outside();
    let here = match location {
        Some(location) => {
            let name = format!("place {}", region(Some(location))?);
            keep(shared, clock, name, 90.0 * DAY, place(outside.as_ref(), lat, lon), cancel).await?
        }
        None => Value::Null,
    };
    let holidays = keep(shared, clock, "days".into(), 7.0 * DAY, days(outside.as_ref()), cancel).await?;
    let here = if value::truthy(&here) { value::str(&here) } else { String::new() };
    shared.store()?.here.clone_from(&here);
    let offset = match weather.get("offset") {
        Some(offset) => value::number(offset).ok_or_else(|| raised("TypeError"))?,
        None => KST,
    };
    let offset = num::round(offset).ok().and_then(|offset| i32::try_from(offset).ok()).ok_or_else(|| raised("ValueError"))?;
    let at = Offset::from_seconds(offset)
        .and_then(|zone| DateTime::from_timestamp_offset(clock.wall(), zone))
        .map_err(|why| raised(why.py_exception()))?;
    rules::describe(at, lat, lon, &here, &weather, &dated(&holidays)?).map_err(wrong)
}

/// Runs one background stream. False when it failed or he needed the hands.
async fn draw(stage: &Rc<RefCell<Stage>>, shared: &Shared, drawing: Drawing, cancel: &Cancel) -> Result<bool, Stop> {
    drawing.ahead();
    shared.store()?.drawing = Some(drawing.clone());
    let run = shared.outside().draw(stage, drawing.clone(), cancel.clone()).await;
    shared.store()?.drawing = None;
    run?;
    Ok(!(drawing.stop().is_cancelled() || drawing.failed()))
}

/// The first cue that says what the landscape shows.
fn picture(cues: Vec<String>) -> Result<Option<String>, Stop> {
    static PATTERNS: LazyLock<Option<cues::Patterns>> = LazyLock::new(|| cues::Patterns::load().ok());
    let patterns = PATTERNS.as_ref().ok_or_else(|| raised("the patterns of the cues"))?;
    for cue in cues {
        if cues::attr(patterns, &cue, "picture")?.is_some_and(|picture| !text::strip(&picture).is_empty()) {
            return Ok(Some(cue));
        }
    }
    Ok(None)
}

/// Ask only for the landscape. The painting and the live actor share one perch.
async fn imagine(
    stage: &Rc<RefCell<Stage>>,
    shared: &Shared,
    clock: &Clock,
    now: &Object,
    model: &str,
    cancel: &Cancel,
) -> Result<Option<World>, Stop> {
    let area = now.get("area").and_then(Value::as_str).unwrap_or_default();
    let night = now.get("light").ok_or_else(|| raised("KeyError"))? == "night";
    let mut asked: Object = now
        .iter()
        .filter(|(name, _)| !matches!(name.as_str(), "kind" | "area"))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let views: Vec<Value> = {
        let store = shared.store()?;
        let worlds = &store.rules.worlds;
        let last = worlds.get(worlds.len().saturating_sub(5)..).unwrap_or_default();
        last.iter().filter(|world| world.region == area).map(|world| Value::String(world.about.clone())).collect()
    };
    asked.insert("previous views".into(), Value::Array(views));
    if night {
        asked.insert("perch".into(), "moon: leave a starry sky for the little fishing moon; do not paint the moon itself".into());
    }
    let outside = shared.outside();
    let new = NewStream {
        id: "world".into(),
        model: model.to_owned(),
        user: num::json_dumps(&Value::Object(asked), false, false, false),
        situation: "ambient".into(),
        system: Some(outside.brief()),
        rank: HANDS,
        limit: 900,
    };
    let stream = outside.stream(stage, new)?;
    if draw(stage, shared, Drawing::Stream(Rc::clone(&stream)), cancel).await? {
        let cues = stream.borrow().rules.cues.clone();
        if let Some(description) = picture(cues)? {
            let (about, cues) = outside.compose(stage, &description, night)?;
            let kind = now.get("kind").map(value::str).ok_or_else(|| raised("KeyError"))?;
            return Ok(Some(World { kind, about, shape: None, made: clock.wall(), cues, region: area.to_owned() }));
        }
    }
    let stream = stream.borrow();
    if !stream.out.stop.is_cancelled() {
        shared.store()?.spoiled = clock.wall();
        tracing::warn!(target: "foresight", "no landscape: {}", stream.out.error.as_deref().unwrap_or("missing picture"));
    }
    Ok(None)
}

/// Don't exchange the current world for one whose paper never arrived.
async fn develop(stage: &Rc<RefCell<Stage>>, shared: &Shared, world: &World, cancel: &Cancel) -> Result<bool, Stop> {
    static MATERIAL: LazyLock<Option<Re>> = LazyLock::new(|| Re::new(r#"\bdata-material="([\w.-]+)""#, Flags::EMPTY).ok());
    let materials = stage.borrow().config.materials.clone();
    let joined = world.cues.concat();
    let pattern = MATERIAL.as_ref().ok_or_else(|| raised("the pattern of the materials"))?;
    for found in pattern.finditer(&joined)? {
        let key = found.group(1).unwrap_or_default();
        let file = materials.join(key);
        if let Some(mut job) = shared.outside().job(stage, &file) {
            let Ok(done) = until(cancel, job.wait_for(Option::is_some)).await.map(|done| done.map(|done| done.clone())) else {
                painter::studio(stage).give_up(&job);
                return Err(Stop::Cancelled);
            };
            let painted = done.is_ok_and(|done| matches!(done, Some(Ok(()))));
            // The painter may be busy or offline.
            if !painted {
                tracing::info!(target: "foresight", "world without {key} yet");
                return Ok(false);
            }
        }
        if !file.is_file() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A new world for the resting screen when the present one is no longer true, or has been looked at for long enough; none
/// when nothing is due.
#[allow(clippy::too_many_arguments, reason = "what Python's `ambient` takes, and the stage")]
async fn ambient(
    stage: &Rc<RefCell<Stage>>,
    shared: &Shared,
    clock: &Clock,
    screen: &Screen,
    model: &str,
    awake: bool,
    cancel: &Cancel,
) -> Result<Option<World>, Stop> {
    let world = {
        let _work = until(cancel, shared.work.enter()).await?;
        let area = region(screen.nearby.as_ref())?;
        // Of one that fits every shape: when it was made and what kind of moment it shows.
        let last = shared
            .store()?
            .rules
            .world(&screen.hello, &area)
            .map_err(wrong)?
            .filter(|world| world.shape.is_none())
            .map(|world| (world.made, world.kind.clone()));
        let age = last.as_ref().map_or(f64::INFINITY, |(made, _)| clock.wall() - made);
        let since = clock.wall() - shared.store()?.spoiled;
        if (if since < age { since } else { age }) < WORLD_GAP {
            return Ok(None);
        }
        let mut now = moment(stage, shared, clock, screen.nearby.as_ref(), cancel).await?;
        now.insert("area".into(), area.into());
        let interval = screen
            .hello
            .get("postcardMinutes")
            .and_then(value::number)
            .filter(|minutes| [15.0, 30.0, 40.0, 60.0, 120.0].contains(minutes))
            .map_or(WORLD_LASTS, |minutes| minutes * MINUTE);
        if let Some((_, kind)) = last
            && now.get("kind").and_then(Value::as_str) == Some(kind.as_str())
            && !(awake && age >= interval)
        {
            return Ok(None);
        }
        let free = shared.free.set.get();
        if free { imagine(stage, shared, clock, &now, model, cancel).await? } else { None }
    };
    let Some(world) = world else { return Ok(None) };
    if !develop(stage, shared, &world, cancel).await? {
        shared.store()?.spoiled = clock.wall();
        return Ok(None);
    }
    let mut store = shared.store()?;
    for old in &mut store.rules.worlds {
        if old.region == world.region {
            old.cues.clear(); // only what it was is remembered
        }
    }
    store.rules.worlds.push(world.clone());
    let surplus = store.rules.worlds.len().saturating_sub(12);
    store.rules.worlds.drain(..surplus);
    store.save();
    Ok(Some(world))
}

/// A guess of the model at what he asks next; what is missing raises where Python reads it.
struct Guess(Vec<(String, Json)>);

impl Guess {
    fn get(&self, name: &str) -> Result<&Json, Stop> {
        self.0.iter().find(|(had, _)| had == name).map(|(_, value)| value).ok_or_else(|| raised("KeyError"))
    }

    fn words(&self, name: &str) -> Result<String, Stop> {
        Ok(match self.get(name)? {
            Json::Text(words) => words.clone(),
            Json::Null => "None".into(),
            Json::Bool(true) => "True".into(),
            Json::Bool(false) => "False".into(),
            Json::Int(n) => n.to_string(),
            Json::Big(n) => n.clone(),
            Json::Float(n) => num::float_str(*n),
            Json::List(_) | Json::Object(_) => return Err(raised("TypeError")),
        })
    }

    fn number(&self, name: &str) -> Result<f64, Stop> {
        match self.get(name)? {
            Json::Bool(yes) => Ok(f64::from(u8::from(*yes))),
            Json::Int(n) => Ok(*n as f64),
            Json::Big(n) => Ok(num::float_of(n).map_err(|_why| raised("OverflowError"))?),
            Json::Float(n) => Ok(*n),
            Json::Null | Json::Text(_) | Json::List(_) | Json::Object(_) => Err(raised("TypeError")),
        }
    }
}

/// What stands between the first `[` and the last `]` of the reply, as `json.loads` reads it.
fn guesses(said: &str) -> Result<Vec<Guess>, Stop> {
    let Some((first, last)) = said.find('[').zip(said.rfind(']')).filter(|(first, last)| first < last) else { return Ok(Vec::new()) };
    let listed = said.get(first..=last).unwrap_or_default();
    let (read, long) = raw_decode(listed, true).ok_or_else(|| raised("JSONDecodeError"))?;
    let Json::List(read) = read else { return Err(raised("JSONDecodeError")) };
    if !listed.get(long..).unwrap_or_default().trim_matches([' ', '\t', '\r', '\n']).is_empty() {
        return Err(raised("JSONDecodeError"));
    }
    read.into_iter()
        .map(|guess| match guess {
            Json::Object(fields) => Ok(Guess(fields)),
            Json::Null | Json::Bool(_) | Json::Int(_) | Json::Big(_) | Json::Float(_) | Json::Text(_) | Json::List(_) => {
                Err(raised("TypeError"))
            }
        })
        .collect()
}

/// What the model is told of him and of now (`user` of `foresee`).
fn telling(now: &Object, past: Object, store: &Store, just: Option<&Value>) -> Result<Value, Stop> {
    let missing = || raised("KeyError");
    let mut moment = Map::new();
    for name in ["now", "season", "days", "place", "weather"] {
        moment.insert(name.into(), now.get(name).ok_or_else(missing)?.clone());
    }
    let asked = store.rules.asked.get(store.rules.asked.len().saturating_sub(60)..).unwrap_or_default();
    let mut answered = Vec::with_capacity(asked.len());
    for one in asked {
        answered.push(Value::String(told(one.get("at").ok_or_else(missing)?, one.get("ask").ok_or_else(missing)?)?));
    }
    let wishes: Object = store
        .rules
        .wishes
        .iter()
        .map(|(name, wish)| {
            let of_it = format!("{} (prepared {} times, used {})", wish.ask, num::fixed(wish.made, 1), num::fixed(wish.used, 1));
            (name.clone(), Value::String(of_it))
        })
        .collect();
    let mut user = Map::new();
    user.insert("now".into(), Value::Object(moment));
    user.extend(past);
    user.insert("answered_on_screen".into(), answered.into());
    user.insert("earlier_wishes".into(), Value::Object(wishes));
    user.insert("ready_already".into(), store.rules.ready.iter().map(|ready| Value::String(ready.ask.clone())).collect());
    let just = just.map(|just| {
        let mut just = just.clone();
        if let Some(data) = just.get_mut("data") {
            let whole = num::json_dumps(data, false, false, false);
            *data = Value::String(whole.chars().take(1500).collect());
        }
        just
    });
    user.insert("just_now".into(), just.unwrap_or_default());
    Ok(Value::Object(user))
}

/// Chooses the few requests most probable next and prepares them.
async fn foresee(
    stage: &Rc<RefCell<Stage>>,
    shared: &Shared,
    clock: &Clock,
    screen: &Screen,
    rooms: &dyn Rooms,
    model: &str,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let _work = until(cancel, shared.work.enter()).await?;
    {
        let mut store = shared.store()?;
        store.tidy(screen.nearby.as_ref(), clock.wall())?;
        if store.rules.just.is_none() && clock.wall() - store.foreseen < WORLD_LASTS {
            return Ok(());
        }
    }
    until(cancel, shared.free.wait()).await?;
    let just = {
        let mut store = shared.store()?;
        store.foreseen = clock.wall();
        store.rules.just.take()
    };
    let now = moment(stage, shared, clock, screen.nearby.as_ref(), cancel).await?;
    let memory = stage.borrow().config.share.join("memory.db");
    let outside = shared.outside();
    let past = behind(&shared.behind, cancel, outside.history(memory)).await??;
    let user = telling(&now, past, &*shared.store()?, just.as_ref())?;
    let user = num::json_dumps(&user, false, false, false);
    let models = outside.models(stage);
    let chosen = model.to_owned();
    let reply = async move { models.complete(&chosen, FORESEE, &user, 1200, None, &Cancel::new()).await };
    let reply = behind(&shared.behind, cancel, reply).await??;

    let mut ranked = Vec::new();
    for guess in guesses(&reply)? {
        let worth = shared.store()?.rules.worth(&guess.words("wish")?, guess.number("chance")?).map_err(wrong)?;
        ranked.push((-worth, guess));
    }
    ranked.sort_by(|(a, _), (b, _)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    for (_, guess) in &ranked {
        // Python's line of the log reads these of every guess before any is prepared.
        guess.get("ask")?;
        guess.get("chance")?;
    }
    tracing::info!(target: "foresight", "{} foreseen", ranked.len());
    let mut new = 0;
    let location = screen.nearby.as_ref().and_then(Value::as_object);
    let spot = rules::here(location).map_err(wrong)?;
    let midnight = (((clock.wall() + KST) / DAY).floor() + 1.0) * DAY - KST;
    for (_, guess) in ranked {
        if new >= READY_AT_ONCE {
            break;
        }
        let wish = guess.words("wish")?;
        let chance = guess.number("chance")?;
        {
            let store = shared.store()?;
            if store.rules.worth(&wish, chance).map_err(wrong)? < WORTH {
                continue;
            }
            let mut had = false;
            for ready in store.rules.ready.iter().filter(|ready| ready.wish == wish) {
                if ready.fits(&screen.hello).map_err(wrong)? {
                    had = true;
                    break;
                }
            }
            if had {
                continue;
            }
        }
        let ask = guess.words("ask")?;
        let free = shared.free.set.get();
        let answer = if free { until(cancel, rooms.produce(ask.clone(), screen.clone())).await?? } else { None };
        {
            let mut store = shared.store()?;
            // he has moved on meanwhile: think again when he is done
            if store.rules.just.is_some() || !shared.free.set.get() {
                store.foreseen = 0.0;
                break;
            }
        }
        let Some(answer) = answer else { continue };
        let shown = answer
            .borrow()
            .rules
            .data
            .as_object()
            .ok_or_else(|| raised("AttributeError"))?
            .keys()
            .any(|key| !matches!(key.as_str(), "now" | "asked" | "not_found"));
        if !shown {
            continue;
        }
        let fresh = clock.wall() + guess.number("fresh_minutes")? * MINUTE;
        let until_then = if midnight < fresh { midnight } else { fresh };
        let shape = rules::shape(&screen.hello).map_err(wrong)?;
        let ready = Prepared { wish, ask, chance, until: until_then, shape, r#where: spot, stream: Rc::clone(&answer) };
        shared.store()?.rules.ready.push(ready);
        if draw(stage, shared, Drawing::Answer(Rc::clone(&answer)), cancel).await? {
            new = new.saturating_add(1);
        } else {
            let mut store = shared.store()?;
            if let Some(at) = store.place_of(&answer) {
                store.rules.ready.remove(at);
            }
        }
    }
    Ok(())
}

/// The prepared answer to these words, if there is one that means the same.
async fn matching(
    stage: &Rc<RefCell<Stage>>,
    shared: &Shared,
    clock: &Clock,
    ask: &str,
    hello: &Object,
    cancel: &Cancel,
) -> Result<Option<Rc<RefCell<Answer>>>, Stop> {
    let mut ready: Vec<(bool, String, Rc<RefCell<Answer>>)> = Vec::new();
    let (before, here) = {
        let store = shared.store()?;
        for one in &store.rules.ready {
            if !one.stream.borrow().rules.stream.cues.is_empty() && clock.wall() < one.until {
                ready.push((!one.fits(hello).map_err(wrong)?, one.ask.clone(), Rc::clone(&one.stream)));
            }
        }
        if ready.is_empty() {
            return Ok(None);
        }
        let before = match store.rules.asked.last() {
            Some(last) => last.get("ask").ok_or_else(|| raised("KeyError"))?.clone(),
            None => Value::Null,
        };
        (before, store.here.clone())
    };
    ready.sort_by_key(|(misfit, _, _)| *misfit);
    let plain = |words: &str| words.chars().filter(|c| text::is_alnum(*c)).collect::<String>();
    let wanted = plain(ask);
    if let Some((_, _, answer)) = ready.iter().find(|(_, had, _)| plain(had) == wanted) {
        return Ok(Some(Rc::clone(answer)));
    }
    let listed: Vec<&str> = ready.iter().map(|(_, ask, _)| ask.as_str()).collect();
    let n = same(stage, shared, clock, ask, &listed, &before, &here, cancel).await?;
    Ok(n.checked_sub(1).and_then(|at| ready.get(at)).map(|(_, _, answer)| Rc::clone(answer)))
}

/// Which of `asks` (from 1) these words mean, or 0; also 0 when the judge is away or slow.
#[allow(clippy::too_many_arguments, reason = "what Python's `same` takes, and the stage")]
async fn same(
    stage: &Rc<RefCell<Stage>>,
    shared: &Shared,
    clock: &Clock,
    ask: &str,
    asks: &[&str],
    before: &Value,
    here: &str,
    cancel: &Cancel,
) -> Result<usize, Stop> {
    let listed: Vec<String> = asks.iter().enumerate().map(|(i, ask)| format!("{}. {ask}", i.saturating_add(1))).collect();
    let user = format!(
        "The person is in {}.\nFinished answers to:\n{}\n\nBefore: {}\nThe person says now: {ask}\n\n{VERDICT}",
        if here.is_empty() { "Korea" } else { here },
        listed.join("\n"),
        value::str_or(Some(before), "-"),
    );
    let outside = shared.outside();
    // Nobody stands in for the one who has the last word on whether two requests mean the same.
    let chosen = match outside.fast() {
        Ok(chosen) => chosen,
        Err(why) => {
            tracing::warn!(target: "foresight", "match: {}", words_of(&why));
            return Ok(0);
        }
    };
    let models = outside.models(stage);
    let late = Cancel::new();
    let heard = Rc::<RefCell<String>>::default();
    let into = Rc::clone(&heard);
    let request = Request { model: &chosen, system: SAME, user: Value::String(user), max_tokens: 600, effort: None, hurried: false };
    let call = models.stream(request, late.clone(), move |event| {
        if let velody_out::net::StreamEvent::Delta(text) = event {
            into.borrow_mut().push_str(&text);
        }
    });
    let said = clock.timeout(PATIENCE_S, behind(&shared.behind, cancel, call)).await;
    let why = match said {
        Err(_late) => "TimeoutError".to_owned(),
        Ok(Err(stop)) => return Err(stop),
        Ok(Ok(Err(why))) => why.kind().to_owned(),
        Ok(Ok(Ok(()))) => {
            let heard = heard.borrow();
            let n = text::strip(&heard);
            if !text::isdigit_all(n) {
                return Ok(0);
            }
            return match num::int_of(n) {
                Ok(n) => Ok(usize::try_from(n).ok().filter(|n| *n <= asks.len()).unwrap_or(0)),
                Err(num::NumError::Overflow) => Ok(0),
                Err(num::NumError::Value) => Err(raised("ValueError")),
            };
        }
    };
    late.cancel();
    tracing::warn!(target: "foresight", "match: {why}");
    Ok(0)
}

fn words_of(stop: &Stop) -> String {
    match stop {
        Stop::Cancelled => "cancelled".to_owned(),
        Stop::Failed(why) => why.to_string(),
    }
}

/// Held while something is done for him; background work stands still until it is dropped.
pub(crate) struct Busy(Rc<Shared>);

impl Drop for Busy {
    fn drop(&mut self) {
        let left = self.0.answers.get().saturating_sub(1);
        self.0.answers.set(left);
        if left == 0 {
            self.0.free.set();
        }
    }
}

/// How many things are being done for him.
#[cfg(test)]
pub(crate) fn held(stage: &Rc<RefCell<Stage>>) -> Result<usize, Stop> {
    Ok(opened(stage)?.0.answers.get())
}

/// Wraps everything that is done for him (`answering`): the prepared answer that means the same as `ask`, if any.
pub(crate) async fn answering(stage: &Rc<RefCell<Stage>>, ask: String, hello: Object, cancel: &Cancel) -> Result<Answering, Stop> {
    let (shared, clock) = opened(stage)?;
    shared.answers.set(shared.answers.get().saturating_add(1));
    shared.free.clear();
    let busy = Busy(Rc::clone(&shared));
    let found = if ask.is_empty() { None } else { matching(stage, &shared, &clock, &ask, &hello, cancel).await? };
    let mut store = shared.store()?;
    // it went while the judge was thinking: too old now, or taken by the same question asked twice
    let at = found.as_ref().and_then(|answer| store.place_of(answer));
    let ready = at.and_then(|at| store.rules.ready.get(at)).cloned();
    if let Some(drawing) = store.drawing.take() {
        // one that is his answer now belongs to the screen
        let his = matches!((&drawing, &ready), (Drawing::Answer(drawn), Some(ready)) if Rc::ptr_eq(drawn, &ready.stream));
        if !his {
            drawing.stop().cancel();
        }
    }
    if let Some(at) = at {
        store.rules.end(at, true, clock.wall()).map_err(wrong)?;
        store.save();
    }
    drop(store);
    Ok(Answering { ready, busy })
}

/// What he asked and got, from which the next requests grow.
pub(crate) fn answered(stage: &Rc<RefCell<Stage>>, ask: &str, data: &Object, nexts: &[velody_logic::streams::Next]) -> Result<(), Stop> {
    let (shared, clock) = opened(stage)?;
    let offered: Vec<Object> =
        nexts.iter().map(|next| Map::from_iter([("ask".to_owned(), next.ask.clone().map_or(Value::Null, Value::String))])).collect();
    {
        let mut store = shared.store()?;
        store.rules.answered(ask, Some(data), &offered, clock.wall()).map_err(wrong)?;
        store.save();
    }
    shared.changed.set();
    Ok(())
}

/// Answers whose facts are old, or were true somewhere else, go.
pub(crate) fn tidy(stage: &Rc<RefCell<Stage>>, location: Option<&Value>) -> Result<(), Stop> {
    let (shared, clock) = opened(stage)?;
    shared.store()?.tidy(location, clock.wall())
}

/// Somebody has just begun to look (`seen.set`).
pub(crate) fn seen(stage: &Rc<RefCell<Stage>>) -> Result<(), Stop> {
    let (shared, _) = opened(stage)?;
    shared.seen.set();
    Ok(())
}

/// The resting world that is true on a screen of this shape in this neighbourhood.
pub(crate) fn world(stage: &Rc<RefCell<Stage>>, hello: &Object, area: &str) -> Result<Option<World>, Stop> {
    let (shared, _) = opened(stage)?;
    let store = shared.store()?;
    Ok(store.rules.world(hello, area).map_err(wrong)?.cloned())
}

/// The questions whose answers are all drawn and ready (`director.produce` `announce`).
pub(crate) fn ready_asks(stage: &Rc<RefCell<Stage>>) -> Result<Vec<String>, Stop> {
    let (shared, _) = opened(stage)?;
    let store = shared.store()?;
    Ok(store.rules.ready.iter().filter(|ready| *ready.stream.borrow().out.done.borrow()).map(|ready| ready.ask.clone()).collect())
}

/// Her quiet life: what is prepared and what rests on the screens (`live`). Never returns but cancelled.
pub(crate) async fn live(stage: &Rc<RefCell<Stage>>, rooms: Rc<dyn Rooms>, cancel: &Cancel) -> Result<(), Stop> {
    let (shared, clock) = opened(stage)?;
    let (shared, clock, rooms) = (&shared, &clock, rooms.as_ref());
    let answers = async {
        loop {
            shared.changed.clear();
            let step = async {
                let Some(screen) = rooms.screens().next() else { return Ok(()) };
                let model = rooms.model()?;
                foresee(stage, shared, clock, &screen, rooms, &model, cancel).await
            };
            again(step.await, &shared.changed, clock, cancel).await?;
        }
    };
    let worlds = async {
        loop {
            shared.seen.clear();
            let step = async {
                for screen in rooms.screens() {
                    let (model, awake) = (rooms.model()?, rooms.awake());
                    if let Some(world) = ambient(stage, shared, clock, &screen, &model, awake, cancel).await? {
                        until(cancel, rooms.show(world)).await??;
                    }
                }
                Ok::<(), Stop>(())
            };
            again(step.await, &shared.seen, clock, cancel).await?;
        }
    };
    let ended: (Result<(), Stop>, Result<(), Stop>) = tokio::join!(biased; answers, worlds);
    ended.0.and(ended.1)
}

/// Between two steps of her inner life: until there is something new, a minute at most. One bad look-up must not end it.
async fn again(step: Result<(), Stop>, sooner: &Event, clock: &Clock, cancel: &Cancel) -> Result<(), Stop> {
    match step {
        Ok(()) => {}
        Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        Err(Stop::Failed(why)) => tracing::error!(target: "foresight", "background: {why}"),
    }
    if let Ok(woken) = clock.timeout(MINUTE, until(cancel, sooner.wait())).await {
        woken?;
    }
    Ok(())
}
