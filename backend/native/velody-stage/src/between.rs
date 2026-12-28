//! What passes between two slices and belongs to neither.
#![allow(dead_code, reason = "the frame of the stage: filled in by the slices; whoever collects the last of them takes this away")]

use crate::answer::Answer;
use crate::foresight::Busy;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use tokio::sync::oneshot;
use velody_logic::director::Object;
use velody_logic::foresight::{Prepared, World};
use velody_serve::Stop;

/// `Stream.__init__`.
pub(crate) struct NewStream {
    pub id: String,
    pub model: String,
    pub user: String,
    pub situation: String,
    /// `None`: the system prompt of the screen.
    pub system: Option<String>,
    pub rank: i64,
    pub limit: i64,
}

/// `Answer.__init__`.
pub(crate) struct NewAnswer {
    pub id: String,
    pub model: String,
    pub ask: String,
    pub data: Object,
    pub hello: Object,
    pub situation: String,
    pub before: Option<Vec<String>>,
    pub facts: Option<oneshot::Receiver<Option<Value>>>,
    pub choices: Vec<Value>,
    pub optional: bool,
    pub past: String,
    pub rank: i64,
}

/// What `answering` gives: the prepared answer that means the same, and the hold on the background work.
pub(crate) struct Answering {
    pub ready: Option<Prepared<Rc<RefCell<Answer>>>>,
    pub busy: Busy,
}

/// An answer on its way to being prepared.
pub(crate) type Produced = Pin<Box<dyn Future<Output = Result<Option<Rc<RefCell<Answer>>>, Stop>>>>;

/// A screen somebody looks at: whose it is, what its page last said of itself, and the neighbourhood it permits.
#[derive(Clone)]
pub(crate) struct Screen {
    pub device: Rc<str>,
    pub hello: Object,
    pub nearby: Option<Value>,
}

/// What `live` asks of the screens (`director.inner_life`): Python hands it these as callbacks.
pub(crate) trait Rooms {
    /// Every screen that is watched, the last used first. The order is taken now; whether one is watched and what it says of
    /// itself is read when it is reached, which may be long after.
    fn screens(&self) -> Box<dyn Iterator<Item = Screen>>;
    /// The facts for a request nobody has made yet, as an answer that has not been run; none when nothing can be shown. Only
    /// for the screen of `screen.device` while it is watched and its hello is the one given.
    fn produce(&self, ask: String, screen: Screen) -> Produced;
    /// A new resting world for the screens that rest and whose world (`Session.world`) is this one.
    fn show(&self, world: World) -> Pin<Box<dyn Future<Output = Result<(), Stop>>>>;
    fn awake(&self) -> bool;
    fn model(&self) -> String;
}

/// What `look_up` and `look_up_stream` are asked.
pub(crate) struct LookUp {
    pub ask: String,
    pub model: String,
    pub have: Option<Object>,
    pub location: Option<Value>,
    pub said: String,
    pub guests: bool,
    pub facts_only: bool,
    pub ahead: bool,
}

/// What `song_concept.course` is asked.
pub(crate) struct Course {
    pub track: Object,
    pub scenes: Vec<Value>,
    pub palette: Vec<String>,
    pub model: String,
    pub found: Option<Rc<crate::concept::Evidence>>,
}

/// What `song_space.described` is asked.
pub(crate) struct Described {
    pub about: String,
    pub scenes: Vec<Value>,
    pub text: BTreeMap<i64, String>,
    pub sheet: BTreeMap<String, String>,
    pub ink: String,
    pub palette: Vec<String>,
    pub seen: Option<Object>,
    pub past: Vec<String>,
    pub wishes: String,
    pub model: String,
    pub first: usize,
}

/// The journey of a song, and its scenes by number.
pub(crate) type Scenes = (Object, BTreeMap<i64, Object>);
