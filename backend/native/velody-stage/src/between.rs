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
pub(crate) type Produced = Pin<Box<dyn Future<Output = Option<Rc<RefCell<Answer>>>>>>;

/// What `live` asks of the screens (`director.inner_life`): Python hands it these as callbacks.
pub(crate) trait Rooms {
    /// The hello and the neighbourhood of every screen that is watched, the last used first.
    fn screens(&self) -> Vec<(Object, Option<Value>)>;
    /// The facts for a request nobody has made yet, as an answer that has not been run; none when nothing can be shown.
    fn produce(&self, ask: String, hello: Object) -> Produced;
    /// A new resting world for the screens it is true on.
    fn show(&self, world: World) -> Pin<Box<dyn Future<Output = ()>>>;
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
