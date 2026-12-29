//! What both halves of the look-up need: the ways outside, what is remembered, the neighbours and how Python reads the values
//! that services send. Apart from `Stage`, so that the judge's door takes these files in as they are.

use super::models::{Failed, Models};
use serde_json::Value;
use std::borrow::Cow;
use std::fmt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use velody_logic::company_read::seoul;
use velody_logic::lookup::{self, Object};
use velody_logic::phrases::Patterns;
use velody_logic::py::date::{DateError, DateTime};
use velody_logic::py::re::ReError;
use velody_logic::py::{num, value};
use velody_logic::sys;
use velody_out::model_choice::Models as Choice;
use velody_out::net::OutError;
use velody_out::web::{Lookups, Remembered, WebError};
use velody_serve::{Cancel, Clock, TaskSet};

/// Where the gateway of models says which the boss has chosen for a role; only the file of his choice is read here.
const MODELS_URL: &str = "http://127.0.0.1:10100/v1";

pub(crate) type Later<T> = Pin<Box<dyn Future<Output = T>>>;

/// Why something could not be looked up. No words of his are in what it shows.
#[derive(Clone, Debug)]
pub(crate) enum Fail {
    /// `LookupError`: there is no such thing.
    Lookup,
    /// `solids.Person`: a photo of a real person is not made into 3D.
    Person,
    /// Anything else: its kind.
    Other(String),
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lookup => f.write_str("LookupError"),
            Self::Person => f.write_str("Person"),
            Self::Other(kind) => f.write_str(kind),
        }
    }
}

impl std::error::Error for Fail {}

pub(crate) fn fail(kind: &str) -> Fail {
    Fail::Other(kind.to_owned())
}

// Of a call that failed only the kind goes on to the log: what a service answered may repeat his words.
impl From<WebError> for Fail {
    fn from(why: WebError) -> Self {
        if let WebError::Net(net) = why { Self::from(net) } else { Self::Other(why.to_string()) }
    }
}

impl From<OutError> for Fail {
    fn from(why: OutError) -> Self {
        fail(why.kind())
    }
}

impl From<Failed> for Fail {
    fn from(why: Failed) -> Self {
        if let Failed::Call(call) = why { Self::from(call) } else { Self::Other(why.to_string()) }
    }
}

impl From<lookup::Error> for Fail {
    fn from(why: lookup::Error) -> Self {
        Self::Other(why.name().to_owned())
    }
}

impl From<serde_json::Error> for Fail {
    fn from(_: serde_json::Error) -> Self {
        fail("JSONDecodeError")
    }
}

impl From<num::NumError> for Fail {
    fn from(why: num::NumError) -> Self {
        fail(if matches!(why, num::NumError::Overflow) { "OverflowError" } else { "ValueError" })
    }
}

impl From<DateError> for Fail {
    fn from(why: DateError) -> Self {
        fail(why.py_exception())
    }
}

impl From<ReError> for Fail {
    fn from(why: ReError) -> Self {
        Self::Other(why.to_string())
    }
}

impl From<std::io::Error> for Fail {
    fn from(_: std::io::Error) -> Self {
        fail("OSError")
    }
}

/// What the look-up asks of the other parts of the stage. Their tasks are Python's threads: nothing cancels them.
pub(crate) trait Others {
    /// `finder.photos(en, ko, 3, free, product=product)`.
    fn photos(&self, en: String, ko: String, free: bool, product: bool) -> Later<Result<Vec<Value>, Fail>>;
    /// `painter.cut`.
    fn cut(&self, photo: String) -> Later<Result<String, Fail>>;
    /// `finder.solid(en, ko)`.
    fn solid(&self, en: String, ko: String) -> Later<Result<Option<Object>, Fail>>;
    /// `solids.order`: the key of the 3D file to come.
    fn order(&self, source: String) -> Later<Result<Option<String>, Fail>>;
    /// `solids.job(path)` is under way.
    fn making(&self, file: &Path) -> bool;
    /// `maps.paint`.
    fn paint(&self, lat: Value, lon: Value, zoom: u32) -> Later<Result<String, Fail>>;
}

/// Where the look-up keeps and reads.
pub(crate) struct Places {
    /// The phone's last state.
    pub state: PathBuf,
    /// The observer's log of the sessions on the workstation.
    pub work_log: PathBuf,
    pub materials: PathBuf,
    /// The file of the boss's choice of models.
    pub models_file: PathBuf,
    /// The stage's address, which YouTube checks.
    pub stage_url: String,
    pub map_credit: &'static str,
}

/// One look-up house for the whole stage.
pub(crate) struct House {
    pub clock: Clock,
    pub models: Models,
    pub choice: Choice,
    pub web: Arc<Lookups>,
    pub phrases: Patterns,
    pub at: Places,
    pub others: Box<dyn Others>,
    /// Python's thread pools: what was asked goes on when whoever asked has left.
    behind: TaskSet,
    pub place_names: Remembered<(u64, u64), Value>,
    pub places: Remembered<String, Arc<Object>>,
    pub skies: Remembered<(u64, u64), Arc<Object>>,
    pub quotes: Remembered<(String, i64), Arc<Object>>,
}

impl House {
    pub(crate) fn new(clock: Clock, models: Models, web: Arc<Lookups>, at: Places, others: Box<dyn Others>) -> Result<Rc<Self>, Fail> {
        let day = Duration::from_secs(86_400);
        Ok(Rc::new(Self {
            clock,
            models,
            choice: Choice::new(MODELS_URL, at.models_file.clone()),
            web,
            phrases: Patterns::load().map_err(Fail::Other)?,
            at,
            others,
            behind: TaskSet::new(&Cancel::new(), sys::report),
            place_names: Remembered::new(day),
            places: Remembered::new(day),
            skies: Remembered::new(Duration::from_secs(600)),
            quotes: Remembered::new(Duration::from_secs(20)),
        }))
    }

    /// Starts `work` at once on a task of its own; what it gives is heard by whoever still waits.
    pub(crate) fn aside<T: 'static>(&self, work: impl Future<Output = T> + 'static) -> oneshot::Receiver<T> {
        let (tell, told) = oneshot::channel();
        self.behind.spawn("look-up", |_never| async move {
            drop(tell.send(work.await));
            Ok(())
        });
        told
    }

    /// `future.result(seconds)`.
    pub(crate) async fn within<T>(&self, seconds: f64, told: oneshot::Receiver<Result<T, Fail>>) -> Result<T, Fail> {
        match self.clock.timeout(seconds, told).await {
            Ok(Ok(done)) => done,
            Ok(Err(_dropped)) => Err(fail("RuntimeError")),
            Err(_late) => Err(fail("TimeoutError")),
        }
    }

    /// `datetime.now(SEOUL)`.
    pub(crate) fn now(&self) -> Result<DateTime, Fail> {
        self.at_wall(self.clock.wall())
    }

    pub(crate) fn at_wall(&self, seconds: f64) -> Result<DateTime, Fail> {
        let zone = seoul().map_err(|_why| fail("ZoneInfoNotFoundError"))?;
        Ok(DateTime::from_timestamp_in(seconds, &zone)?)
    }

    /// Waits for what goes on after an answer.
    pub(crate) async fn settle(&self) {
        self.behind.join().await;
        self.web.settle().await;
        self.models.tables.settle().await;
    }
}

/// Whoever holds a look-up house: the stage, and the judge's door.
pub(crate) trait Homes {
    fn house(self: &Rc<Self>) -> Result<Rc<House>, Fail>;
}

/// `value[key]`
pub(crate) fn get<'v>(value: &'v Value, key: &str) -> Result<&'v Value, Fail> {
    match value {
        Value::Object(map) => map.get(key).ok_or_else(|| fail("KeyError")),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => Err(fail("TypeError")),
    }
}

/// `value.get(key)`
pub(crate) fn soft<'v>(value: &'v Value, key: &str) -> Result<Option<&'v Value>, Fail> {
    value.as_object().map(|map| map.get(key)).ok_or_else(|| fail("AttributeError"))
}

/// `value.get(key) or None`
pub(crate) fn some<'v>(value: &'v Value, key: &str) -> Result<Option<&'v Value>, Fail> {
    Ok(soft(value, key)?.filter(|found| value::truthy(found)))
}

/// `value[at]`
pub(crate) fn nth(value: &Value, at: usize) -> Result<Cow<'_, Value>, Fail> {
    match value {
        Value::Array(items) => items.get(at).map(Cow::Borrowed).ok_or_else(|| fail("IndexError")),
        Value::String(said) => said.chars().nth(at).map(|c| Cow::Owned(Value::from(c.to_string()))).ok_or_else(|| fail("IndexError")),
        Value::Object(_) => Err(fail("KeyError")),
        Value::Null | Value::Bool(_) | Value::Number(_) => Err(fail("TypeError")),
    }
}

/// `for item in value`
pub(crate) fn each(value: &Value) -> Result<Vec<Cow<'_, Value>>, Fail> {
    Ok(match value {
        Value::Array(items) => items.iter().map(Cow::Borrowed).collect(),
        Value::Object(map) => map.keys().map(|key| Cow::Owned(Value::from(key.as_str()))).collect(),
        Value::String(said) => said.chars().map(|c| Cow::Owned(Value::from(c.to_string()))).collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) => return Err(fail("TypeError")),
    })
}

/// A text where Python uses a method of `str`.
pub(crate) fn words(value: &Value) -> Result<&str, Fail> {
    value.as_str().ok_or_else(|| fail("TypeError"))
}

/// A number that Python reckons with.
pub(crate) fn real(value: &Value) -> Result<f64, Fail> {
    value::number(value).ok_or_else(|| fail("TypeError"))
}

/// `round(value, digits)`: a whole number stays one.
pub(crate) fn rounded(value: &Value, digits: i64) -> Result<Value, Fail> {
    if value.is_i64() || value.is_u64() {
        return Ok(value.clone());
    }
    if let Value::Bool(is) = value {
        return Ok(Value::from(i64::from(*is)));
    }
    Ok(Value::from(num::round_to(real(value)?, digits)?))
}

/// An object of these entries, in this order.
pub(crate) fn object<const N: usize>(entries: [(&str, Value); N]) -> Object {
    entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect()
}
