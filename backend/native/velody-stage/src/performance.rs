//! S6, a performance and what he wishes of it (`performance.py`, `wishes.py`): a song performed with the whole screen, as one
//! take through one space.
//!
//! First the song is heard. From its measurements, its words and the sheet of its world comes a description of the space: at
//! once by rule, and then, while the song is prepared or already playing, by a model. The page lays the camera's way through
//! it, builds it and finds a place for every line; so there is nothing to be sent in time: all lines go to the page as soon
//! as they are known. What is described later begins ahead of the camera. The clock is the page's.
//!
//! What is reckoned of a performance is `velody_logic::performance`, of the wishes `velody_logic::wishes`.

#[cfg(test)]
mod course;

use crate::between::{Described, Scenes};
use crate::concept::{self, Concept, Course, Look};
use crate::dance::{self, NoDance, Song};
use crate::foresight::{Later, raised, thread};
use crate::models::{Models, Request};
use crate::songs::{self, Gen, Give};
use crate::state::{Session, Stage};
use crate::{board, direction, links};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use tokio::sync::mpsc;
use velody_logic::cues::{self, Patterns};
use velody_logic::director::Object;
use velody_logic::performance as rules;
use velody_logic::py::{num, value};
use velody_logic::sing_along::{self, Choice, Moment};
use velody_logic::song_space::{self, Journey, Plan, Scene, Told};
use velody_logic::streams as answers;
use velody_logic::{sys, wishes};
use velody_out::net::StreamEvent;
use velody_serve::{Cancel, Parts, Queue, Stop, Task, TaskSet, Turnstile, WhenFull, until};
use velody_store::editions::Ledger;
use velody_store::glyphs::{Glyphs, SPARE};

/// What the camera reaches sooner stays as it is: the page has it built already.
const AHEAD_S: f64 = 14.0;
/// So long the learning of a dance waits for the words and the style of a song.
const HEARD_S: f64 = 12.0;
/// A new song that can be played waits so long at most for its first lines.
const CURTAIN_S: f64 = 6.0;
/// The number of the title among the lines.
const TITLE: &str = "-1";
/// Characters of a message with a part of a group's package: each has its own time to get through a slow line.
const PIECE: usize = 1 << 18;
/// The journeys of the last songs in a few words, so that the next one is another.
const PAST: usize = 6;
/// A translator that has not said a line by then gets a rival.
const RIVAL_S: f64 = 3.5;
/// The rules of the comparison of two rehearsals (`dance_review.RULESET`).
const COMPARISON: u32 = 2;
const TRANSLATE: &str = include_str!("performance/translate.txt");

static CUES: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);

fn fell(fault: rules::Fault) -> Stop {
    use rules::Fault;
    raised(match fault {
        Fault::Key => "KeyError",
        Fault::Type => "TypeError",
        Fault::Value => "ValueError",
        Fault::Index => "IndexError",
        Fault::Overflow => "OverflowError",
        Fault::Attribute => "AttributeError",
        Fault::Memory => "MemoryError",
        Fault::Space(why) => return Stop::Failed(format!("{why:?}").into()),
        Fault::Sing(why) => return Stop::Failed(format!("{why:?}").into()),
        Fault::Letters(why) => why.py_exception(),
    })
}

fn refused(fault: wishes::Fault) -> Stop {
    match fault {
        wishes::Fault::Type => raised("TypeError"),
        wishes::Fault::Attribute => raised("AttributeError"),
        wishes::Fault::Pattern(why) => Stop::from(why),
    }
}

fn key<'a>(of: &'a Object, name: &str) -> Result<&'a Value, Stop> {
    of.get(name).ok_or_else(|| raised("KeyError"))
}

fn truthy(of: &Object, name: &str) -> bool {
    of.get(name).is_some_and(value::truthy)
}

fn object<const N: usize>(fields: [(&str, Value); N]) -> Object {
    fields.into_iter().map(|(name, value)| (name.to_owned(), value)).collect()
}

fn dumps(of: &Value) -> String {
    num::json_dumps(of, false, false, false)
}

fn title_of(of: &Object) -> String {
    of.get("title").map_or_else(String::new, value::str)
}

// ------------------------------------------------------------------ what he wishes, and what is kept of it

fn wishes_file(stage: &Rc<RefCell<Stage>>) -> PathBuf {
    stage.borrow().config.data.join("wishes.json")
}

/// All that is kept; nothing when the file is not there or cannot be read.
fn all_wishes(file: &std::path::Path) -> Value {
    fs::read_to_string(file).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_else(|| json!({}))
}

/// What holds for a device (`of`).
fn wishes_of(stage: &Rc<RefCell<Stage>>, device: &str) -> Result<Object, Stop> {
    let all = all_wishes(&wishes_file(stage));
    let now = stage.borrow().clock.wall();
    wishes::of(&all, device, now).map_err(refused)
}

/// `_keep`.
fn keep_wishes(stage: &Rc<RefCell<Stage>>, device: &str, held: Object) -> Result<Object, Stop> {
    let file = wishes_file(stage);
    let Value::Object(mut all) = all_wishes(&file) else { return Err(raised("TypeError")) };
    let mut kept = held.clone();
    kept.insert("at".to_owned(), json!(stage.borrow().clock.wall()));
    all.insert(device.to_owned(), Value::Object(kept));
    sys::replace_file_unsynced(&file, 0o666, dumps(&Value::Object(all)).as_bytes())?;
    Ok(held)
}

fn looks(held: &Object) -> Vec<String> {
    held.get("looks").and_then(Value::as_array).into_iter().flatten().map(value::str).collect()
}

/// What of the wishes the rules of a performance read.
fn heeded(held: &Object) -> rules::Wishes {
    rules::Wishes {
        translation: truthy(held, "translation"),
        looks: looks(held),
        color: held.get("color").filter(|color| value::truthy(color)).map(value::str),
    }
}

/// The names in `wish["away"]` or `wish["back"]`, as `set()` takes them.
fn names(wish: &Object, name: &str) -> Result<Vec<String>, Stop> {
    Ok(match wish.get(name) {
        None => Vec::new(),
        Some(Value::Array(list)) => list.iter().map(value::str).collect(),
        Some(Value::String(letters)) => letters.chars().map(String::from).collect(),
        Some(Value::Object(fields)) => fields.keys().cloned().collect(),
        Some(Value::Null | Value::Bool(_) | Value::Number(_)) => return Err(raised("TypeError")),
    })
}

// ------------------------------------------------------------------ one performance

/// The tasks of one performance (`asyncio.TaskGroup`): when one of them fails, all of them end.
struct Group {
    set: TaskSet,
    abort: Cancel,
    failed: RefCell<Option<String>>,
}

impl Group {
    fn fail(&self, why: String) {
        if !self.abort.is_cancelled() {
            *self.failed.borrow_mut() = Some(why);
            self.abort.cancel();
        }
    }
}

/// One track, prepared or on a stage (`Performance`). Its fields are this slice's alone: others call its functions.
pub(crate) struct Performance {
    pub rules: rules::Performance,
    /// The screen it is on; `None` while it is only prepared.
    pub session: Option<Rc<RefCell<Session>>>,
    pub model: String,
    pub task: Option<Task>,
    hello: Object,
    /// Its title and its artist, as far as it has them.
    song: Object,
    /// What he wishes, as it is kept.
    wishes: Object,
    /// The number of its screen: what is still on its way when that is over reaches nobody. 0: it has none.
    moment: i64,
    /// The measurements as they came; empty until there are some.
    beats: Object,
    /// Whether it is a song that is being sung right now, and its measurements until somebody listens.
    sung: bool,
    singing: Option<Gen>,
    /// The mark of the group that dances this play; decided when it goes on stage, and the same until its end.
    troupe: String,
    /// Name -> the line, or the message, as the page has it.
    told: Object,
    telling: Turnstile,
    listening: Option<Task>,
    describing: Option<Task>,
    inviting: Option<Task>,
    translating: Option<Task>,
    sculpting: Option<Task>,
    /// The song's own things that have been tried to be made into 3D, and of those that were, name -> file.
    tried: BTreeSet<String>,
    own: Object,
    /// Beats and sections are there.
    measured: Cancel,
    heard: Cancel,
    /// The beginning can be performed.
    ready: Cancel,
    tasted: Cancel,
    /// What she dances until somebody has thought about it.
    dance: Object,
    /// The real point choreography, once it is known.
    point: Option<Object>,
    /// What the page was last told of all that.
    pointed: Option<Object>,
    /// The moment in which she wants him to sing, as the gateway knows it.
    invited: Option<Value>,
    /// The hand of this play, and with it the world that the song has for those who know it.
    look: Rc<dyn PlayLook>,
    /// The dict of the play as the look reads it: kept the same as `rules.track` (in Python they are one).
    shared: Rc<RefCell<Object>>,
    concept: Rc<RefCell<Concept>>,
    group: Option<Rc<Group>>,
    /// Its course is over: nothing more can be begun in it.
    over: bool,
    /// It has been forgotten, and its course was cancelled.
    forgotten: bool,
}

type Shared = Rc<RefCell<Performance>>;

/// `performance._known`, by track and in the order they came, and `performance.PAST`.
#[derive(Default)]
pub(crate) struct Process {
    known: Vec<(Value, Shared)>,
    past: VecDeque<String>,
    hands: Option<Rc<dyn Hands>>,
    glyphs: OnceCell<Arc<Glyphs>>,
}

impl Process {
    #[cfg(test)]
    pub(crate) fn played(&mut self, hands: Rc<dyn Hands>) {
        self.hands = Some(hands);
    }
}

/// The hand of one play (`song_concept.Look`): what is read of it, and what changes it.
pub(crate) trait PlayLook {
    fn genre(&self) -> Result<String, Stop>;
    fn sheet(&self) -> Result<BTreeMap<String, String>, Stop>;
    fn restyle(&self, looks: Vec<String>) -> Result<bool, Stop>;
}

impl PlayLook for Rc<RefCell<Look>> {
    fn genre(&self) -> Result<String, Stop> {
        concept::genre(self)
    }

    fn sheet(&self) -> Result<BTreeMap<String, String>, Stop> {
        concept::sheet(self)
    }

    fn restyle(&self, looks: Vec<String>) -> Result<bool, Stop> {
        concept::restyle(self, looks)
    }
}

/// The hand of a play and the sheet of the song as it grows.
pub(crate) type Play = (Rc<dyn PlayLook>, Rc<RefCell<Concept>>);

/// What a performance asks of the other slices and of the outside; a judge plays it.
pub(crate) trait Hands {
    fn look(&self, stage: &Rc<RefCell<Stage>>, track: Rc<RefCell<Object>>, model: String, looks: Vec<String>) -> Play;
    fn course(&self, stage: &Rc<RefCell<Stage>>, asked: Course, cancel: Cancel) -> Later<Result<Option<Object>, Stop>>;
    fn dances(&self, stage: &Rc<RefCell<Stage>>, track: &Object, sheet: Option<&BTreeMap<String, String>>) -> Result<Object, Stop>;
    fn made(&self, stage: &Rc<RefCell<Stage>>, track: &Object, plan: &Object) -> Result<Object, Stop>;
    #[allow(clippy::too_many_arguments, reason = "what choreo.plan is asked")]
    fn plan(
        &self,
        stage: &Rc<RefCell<Stage>>,
        track: Object,
        sections: Vec<Value>,
        text: BTreeMap<i64, String>,
        sheet: BTreeMap<String, String>,
        beats: Option<Value>,
        cancel: Cancel,
    ) -> Later<Result<Object, Stop>>;
    fn chain(&self, stage: &Rc<RefCell<Stage>>, kept: Vec<Plan>, coming: Vec<(Scene, Told, Plan)>) -> Result<Vec<Plan>, Stop>;
    fn choose_moment(
        &self,
        stage: &Rc<RefCell<Stage>>,
        track: Object,
        lines: Vec<Value>,
        beats: Value,
        sheet: BTreeMap<String, String>,
        cancel: Cancel,
    ) -> Later<Result<Option<Value>, Stop>>;
    fn described(&self, stage: &Rc<RefCell<Stage>>, asked: Described, cancel: &Cancel) -> Parts<Scenes>;
    fn taste_of(
        &self,
        stage: &Rc<RefCell<Stage>>,
        track: Box<dyn Fn() -> Object>,
        beats: Pin<Box<dyn Future<Output = Object>>>,
        singing: Option<Task>,
        cancel: &Cancel,
    ) -> Parts<Object>;
    fn dance_of(
        &self,
        stage: &Rc<RefCell<Stage>>,
        track: Object,
        heard: dance::Heard,
        playing: Box<dyn Fn() -> bool>,
        cancel: &Cancel,
    ) -> mpsc::Receiver<Result<Object, NoDance>>;
    fn is_danced(&self, stage: &Rc<RefCell<Stage>>, track: &Object, sheet: &BTreeMap<String, String>) -> Result<bool, Stop>;
    /// `music.prepare`.
    fn recording(&self, stage: &Rc<RefCell<Stage>>, track_id: String) -> Later<Result<PathBuf, Stop>>;
    /// `editions.playable`.
    fn playable(&self, stage: &Rc<RefCell<Stage>>, track: Object) -> Later<Result<Option<Value>, Stop>>;
    /// `type_direction.ready`: the cue as the page can use it, and the shapes of its letters.
    fn letters(&self, stage: &Rc<RefCell<Stage>>, cue: String) -> Later<Result<(String, Option<Value>), Stop>>;
    /// `model_choice.pool("lyrics")`.
    fn translators(&self, stage: &Rc<RefCell<Stage>>) -> Result<Vec<String>, Stop>;
    fn models(&self, stage: &Rc<RefCell<Stage>>) -> Models;
    fn send(
        &self,
        stage: &Rc<RefCell<Stage>>,
        session: &Rc<RefCell<Session>>,
        message: Object,
        of: Option<i64>,
        cancel: Cancel,
    ) -> Later<Result<i64, Stop>>;
    fn tell(&self, stage: &Rc<RefCell<Stage>>, message: Object, cancel: Cancel) -> Later<Result<(), Stop>>;
    /// The file of a thing of this name made into 3D from a true photo of it, when it is there. A played hand has no maker.
    fn sculpt(&self, _stage: &Rc<RefCell<Stage>>, _name: String, _cancel: Cancel) -> Later<Result<Option<String>, Stop>> {
        Box::pin(async { Ok(None) })
    }
    fn leave(&self, stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>);
    #[allow(clippy::too_many_arguments, reason = "what Session.answer is asked")]
    fn answer(
        &self,
        stage: &Rc<RefCell<Stage>>,
        session: &Rc<RefCell<Session>>,
        sid: &str,
        ask: String,
        data: Object,
        model: String,
        situation: &str,
    ) -> Result<(), Stop>;
}

struct Real;

impl Hands for Real {
    fn sculpt(&self, stage: &Rc<RefCell<Stage>>, name: String, cancel: Cancel) -> Later<Result<Option<String>, Stop>> {
        let stage = Rc::clone(stage);
        Box::pin(async move { sculpted(&stage, &name, &cancel).await })
    }

    fn look(&self, stage: &Rc<RefCell<Stage>>, track: Rc<RefCell<Object>>, model: String, looks: Vec<String>) -> Play {
        let look = concept::new_look(stage, track, model, looks);
        let concept = Rc::clone(&look.borrow().concept);
        (Rc::new(look), concept)
    }

    fn course(&self, stage: &Rc<RefCell<Stage>>, asked: Course, cancel: Cancel) -> Later<Result<Option<Object>, Stop>> {
        let stage = Rc::clone(stage);
        Box::pin(async move { concept::course(&stage, asked, &cancel).await })
    }

    fn dances(&self, stage: &Rc<RefCell<Stage>>, track: &Object, sheet: Option<&BTreeMap<String, String>>) -> Result<Object, Stop> {
        direction::by_rule(stage, track, sheet)
    }

    fn made(&self, stage: &Rc<RefCell<Stage>>, track: &Object, plan: &Object) -> Result<Object, Stop> {
        direction::made(stage, track, plan)
    }

    fn plan(
        &self,
        stage: &Rc<RefCell<Stage>>,
        track: Object,
        sections: Vec<Value>,
        text: BTreeMap<i64, String>,
        sheet: BTreeMap<String, String>,
        beats: Option<Value>,
        cancel: Cancel,
    ) -> Later<Result<Object, Stop>> {
        let stage = Rc::clone(stage);
        Box::pin(async move { direction::plan(&stage, track, sections, text, sheet, beats, &cancel).await })
    }

    fn chain(&self, stage: &Rc<RefCell<Stage>>, kept: Vec<Plan>, coming: Vec<(Scene, Told, Plan)>) -> Result<Vec<Plan>, Stop> {
        direction::chain(stage, kept, coming)
    }

    fn choose_moment(
        &self,
        stage: &Rc<RefCell<Stage>>,
        track: Object,
        lines: Vec<Value>,
        beats: Value,
        sheet: BTreeMap<String, String>,
        cancel: Cancel,
    ) -> Later<Result<Option<Value>, Stop>> {
        let stage = Rc::clone(stage);
        Box::pin(async move { direction::choose_moment(&stage, track, lines, beats, sheet, &cancel).await })
    }

    fn described(&self, stage: &Rc<RefCell<Stage>>, asked: Described, cancel: &Cancel) -> Parts<Scenes> {
        direction::described(stage, asked, cancel)
    }

    fn taste_of(
        &self,
        stage: &Rc<RefCell<Stage>>,
        track: Box<dyn Fn() -> Object>,
        beats: Pin<Box<dyn Future<Output = Object>>>,
        singing: Option<Task>,
        cancel: &Cancel,
    ) -> Parts<Object> {
        direction::taste_of(stage, track, beats, singing, cancel)
    }

    fn dance_of(
        &self,
        stage: &Rc<RefCell<Stage>>,
        track: Object,
        heard: dance::Heard,
        playing: Box<dyn Fn() -> bool>,
        cancel: &Cancel,
    ) -> mpsc::Receiver<Result<Object, NoDance>> {
        dance::of(stage, track, heard, playing, cancel)
    }

    fn is_danced(&self, stage: &Rc<RefCell<Stage>>, track: &Object, sheet: &BTreeMap<String, String>) -> Result<bool, Stop> {
        let sheet: Object = sheet.iter().map(|(name, said)| (name.clone(), said.clone().into())).collect();
        dance::is_danced(stage, track, Some(&sheet))
    }

    fn recording(&self, stage: &Rc<RefCell<Stage>>, track_id: String) -> Later<Result<PathBuf, Stop>> {
        let fetcher = songs::fetcher(stage);
        Box::pin(async move { fetcher.prepare(&track_id, true).await.map_err(|why| Stop::Failed(format!("MusicError: {why:?}").into())) })
    }

    fn playable(&self, stage: &Rc<RefCell<Stage>>, track: Object) -> Later<Result<Option<Value>, Stop>> {
        let ledger = {
            let config = &stage.borrow().config;
            let mut name = config.data.file_name().unwrap_or_default().to_owned();
            name.push("-library.sqlite3");
            Ledger::new(&config.data.with_file_name(name), &config.web, COMPARISON)
        };
        Box::pin(async move { sys::blocking(move || ledger.playable(&track)).await.map_err(|_gone| raised("the thread is gone")) })
    }

    fn letters(&self, stage: &Rc<RefCell<Stage>>, cue: String) -> Later<Result<(String, Option<Value>), Stop>> {
        let glyphs = {
            let stage = stage.borrow();
            let data = &stage.config.data;
            Arc::clone(
                stage
                    .performances
                    .glyphs
                    .get_or_init(|| Arc::new(Glyphs::new(data.join("fonts"), PathBuf::from(SPARE), data.join("glyphs.db")))),
            )
        };
        Box::pin(async move {
            sys::blocking(move || glyphs.ready(&cue)).await.map_err(|_gone| raised("the thread is gone"))?.map_err(Stop::from)
        })
    }

    fn translators(&self, stage: &Rc<RefCell<Stage>>) -> Result<Vec<String>, Stop> {
        let file = stage.borrow().config.models_file.clone();
        Ok(velody_out::model_choice::Models::new(velody_out::model_choice::BASE_URL, file).pool("lyrics")?)
    }

    fn models(&self, stage: &Rc<RefCell<Stage>>) -> Models {
        let stage = stage.borrow();
        Models::new(stage.models.clone(), stage.clock.clone(), &stage.config.chat_url)
    }

    fn send(
        &self,
        stage: &Rc<RefCell<Stage>>,
        session: &Rc<RefCell<Session>>,
        message: Object,
        of: Option<i64>,
        cancel: Cancel,
    ) -> Later<Result<i64, Stop>> {
        let (stage, session) = (Rc::clone(stage), Rc::clone(session));
        Box::pin(async move { board::send(&stage, &session, message, of, &cancel).await })
    }

    fn tell(&self, stage: &Rc<RefCell<Stage>>, message: Object, cancel: Cancel) -> Later<Result<(), Stop>> {
        let stage = Rc::clone(stage);
        Box::pin(async move { board::tell(&stage, message, &cancel).await })
    }

    fn leave(&self, stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) {
        board::leave(stage, session, None);
    }

    fn answer(
        &self,
        stage: &Rc<RefCell<Stage>>,
        session: &Rc<RefCell<Session>>,
        sid: &str,
        ask: String,
        data: Object,
        model: String,
        situation: &str,
    ) -> Result<(), Stop> {
        links::answer(stage, session, sid.to_owned(), ask, data, model, situation.to_owned())
    }
}

fn hands(stage: &Rc<RefCell<Stage>>) -> Rc<dyn Hands> {
    stage.borrow().performances.hands.clone().unwrap_or_else(|| Rc::new(Real))
}

fn now(stage: &Rc<RefCell<Stage>>) -> f64 {
    stage.borrow().clock.mono()
}

impl Performance {
    /// What the rules read of the screen it is on, and of its tasks, brought up to date.
    fn synced(&mut self) -> &mut rules::Performance {
        self.rules.session = self.session.as_ref().map(|session| session.borrow().away.clone());
        self.rules.listening = self.listening.is_some();
        self.rules.translating = self.translating.is_some();
        self.rules.describing = self.describing.is_some();
        self.rules.inviting = self.inviting.is_some();
        &mut self.rules
    }

    /// Stops what a rule has taken away.
    /// What kind of music it is goes into the track, where its look reads it.
    fn tasted_as(&mut self, taste: &Object) {
        self.rules.track.insert("taste".to_owned(), Value::Object(taste.clone()));
        self.share();
    }

    /// What has become known of the track is in the dict that its look reads.
    fn share(&self) {
        self.shared.borrow_mut().clone_from(&self.rules.track);
    }

    fn drop_taken(&mut self) {
        for (kept, task) in [
            (self.rules.translating, &mut self.translating),
            (self.rules.describing, &mut self.describing),
            (self.rules.inviting, &mut self.inviting),
        ] {
            if !kept && let Some(task) = task.take() {
                task.cancel();
            }
        }
    }

    /// What he wants off the screen as long as this song plays: her, the words.
    fn away(&mut self) -> Result<Vec<String>, Stop> {
        Ok(self.synced().away().map_err(fell)?.into_iter().map(str::to_owned).collect())
    }
}

/// Starts a task in the group of a performance.
fn child<F>(p: &Shared, name: &'static str, body: impl FnOnce(Shared, Cancel) -> F) -> Option<Task>
where
    F: Future<Output = Result<(), Stop>> + 'static,
{
    let group = p.borrow().group.clone()?;
    let shared = Rc::clone(p);
    let owner = Rc::clone(&group);
    Some(group.set.spawn(name, |cancel| {
        let work = body(shared, cancel);
        async move {
            match work.await {
                Err(Stop::Failed(why)) => owner.fail(why.to_string()),
                Ok(()) | Err(Stop::Cancelled) => {}
            }
            Ok(())
        }
    }))
}

macro_rules! beside {
    ($stage:expr, $p:expr, $name:literal, $work:ident) => {{
        let stage = Rc::clone($stage);
        child($p, $name, |p, cancel| async move { $work(&stage, &p, &cancel).await })
    }};
}

fn new_performance(
    stage: &Rc<RefCell<Stage>>,
    mut track: Object,
    hello: Object,
    model: String,
    singing: Option<Gen>,
) -> Result<Shared, Stop> {
    let song = ["title", "artist"]
        .into_iter()
        .filter_map(|name| Some((name.to_owned(), track.get(name).filter(|v| value::truthy(v))?.clone())))
        .collect();
    let device = hello.get("device").and_then(Value::as_str).unwrap_or("").to_owned();
    let held = wishes_of(stage, &device)?;
    let words = match track.get("lyrics").filter(|words| value::truthy(words)) {
        None => &[][..],
        Some(Value::Array(words)) => words,
        Some(_) => return Err(raised("TypeError")),
    };
    let check = match track.get("lyrics_check").filter(|check| value::truthy(check)) {
        None => None,
        Some(check) => Some(check.as_object().ok_or_else(|| raised("AttributeError"))?),
    };
    // not to be used yet
    let unsure = !words.is_empty() && truthy(&track, "video") && !check.is_some_and(|check| truthy(check, "confirmed"));
    let mut own = rules::Performance { wishes: heeded(&held), ..rules::Performance::default() };
    if !unsure {
        own.reword(words).map_err(fell)?;
    }
    // the verse or chorus each line belongs to, in a song of our own
    own.parts = words.iter().map(|line| line.get("part").cloned().unwrap_or(Value::Null)).collect();
    let sung = truthy(&track, "_sung");
    own.whole = !sung;
    let hands = hands(stage);
    // what she dances until somebody has thought about it
    let dance = hands.dances(stage, &track, None)?;
    let shared = Rc::new(RefCell::new(track.clone()));
    let (look, concept) = hands.look(stage, Rc::clone(&shared), model.clone(), looks(&held));
    own.track = std::mem::take(&mut track);
    let p = Rc::new(RefCell::new(Performance {
        rules: own,
        session: None,
        model,
        task: None,
        hello,
        shared,
        song,
        wishes: held,
        moment: 0,
        beats: Map::new(),
        sung,
        singing,
        troupe: String::new(),
        told: Map::new(),
        telling: Turnstile::default(),
        listening: None,
        describing: None,
        inviting: None,
        translating: None,
        sculpting: None,
        tried: BTreeSet::new(),
        own: Map::new(),
        measured: Cancel::new(),
        heard: Cancel::new(),
        ready: Cancel::new(),
        tasted: Cancel::new(),
        dance,
        point: None,
        pointed: None,
        invited: None,
        look,
        concept,
        group: None,
        over: false,
        forgotten: false,
    }));
    let (shared, stages) = (Rc::clone(&p), Rc::clone(stage));
    let task = stage.borrow().tasks.spawn("performance", |cancel| async move {
        run(&stages, &shared, cancel).await;
        Ok(())
    });
    p.borrow_mut().task = Some(task);
    Ok(p)
}

/// The course of it.
async fn run(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: Cancel) {
    let abort = cancel.child_token();
    let group = Rc::new(Group { set: TaskSet::new(&abort, sys::report), abort, failed: RefCell::default() });
    p.borrow_mut().group = Some(Rc::clone(&group));
    match during(stage, p, &group).await {
        Ok(beside) => {
            let p = p.borrow();
            for task in beside.iter().chain([&p.describing, &p.inviting, &p.translating, &p.sculpting]).flatten() {
                task.cancel();
            }
        }
        Err(Stop::Failed(why)) => group.fail(why.to_string()),
        Err(Stop::Cancelled) => {}
    }
    group.set.join().await;
    let mut p = p.borrow_mut();
    if let Some(why) = group.failed.borrow_mut().take() {
        sys::report(format_args!("performance: performance of {} failed: {why}", title_of(&p.rules.track)));
    }
    p.group = None;
    p.over = true;
    p.heard.cancel();
    p.ready.cancel();
}

/// Listens, and keeps what runs beside it until the song has been performed to its end; returns those.
async fn during(stage: &Rc<RefCell<Stage>>, p: &Shared, group: &Group) -> Result<[Option<Task>; 5], Stop> {
    let listening = beside!(stage, p, "listen", listen);
    p.borrow_mut().listening = listening;
    let tasks = [
        beside!(stage, p, "taste", taste),
        beside!(stage, p, "choreograph", choreograph),
        beside!(stage, p, "learn dance", learn_dance),
        beside!(stage, p, "color", color),
        beside!(stage, p, "sleeve", sleeve),
    ];
    let clock = stage.borrow().clock.clone();
    loop {
        {
            let p = p.borrow();
            if p.session.is_some() && p.rules.whole && p.rules.heard {
                let beats = p.rules.beats.as_ref().ok_or_else(|| raised("TypeError"))?;
                if p.rules.now(clock.mono()) > beats.duration.ok_or_else(|| raised("KeyError"))? - 0.5 {
                    return Ok(tasks);
                }
            }
        }
        until(&group.abort, clock.sleep(0.5)).await?;
    }
}

fn set_lines(p: &mut Performance, lines: Value) -> Result<(), Stop> {
    let lines: Vec<sing_along::Line> = serde_json::from_value(lines)?;
    p.rules.place =
        lines.iter().enumerate().map(|(at, line)| Ok((line.n.ok_or_else(|| raised("KeyError"))?, at))).collect::<Result<_, Stop>>()?;
    p.rules.lines = lines;
    p.rules.rough = true;
    Ok(())
}

async fn listen(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let early = {
        let mut p = p.borrow_mut();
        let p = &mut *p;
        if p.sung {
            p.rules.divide().map_err(fell)?;
        }
        let mut known = Vec::new();
        for line in p.rules.track.get("lyrics").filter(|words| value::truthy(words)).and_then(Value::as_array).into_iter().flatten() {
            let line = line.as_object().ok_or_else(|| raised("AttributeError"))?;
            if let Some(at) = line.get("t_ms").filter(|at| !at.is_null()) {
                let at = value::number(at).ok_or_else(|| raised("TypeError"))? / 1000.0;
                known.push(Value::Object(object([("text", key(line, "text")?.clone()), ("t", json!(at))])));
            }
        }
        // near enough to begin with the first lines at once
        let near = !known.is_empty() && !p.sung && known.len() == p.rules.text.len();
        if near {
            let mut unheard = songs::unheard(&p.rules.track, &known)?;
            set_lines(p, unheard.remove("lines").ok_or_else(|| raised("KeyError"))?)?;
        }
        near
    };
    if early {
        changed(stage, p, cancel).await?;
    }
    let parts = {
        let mut p = p.borrow_mut();
        if p.sung { p.singing.take() } else { Some(songs::hear(stage, p.rules.track.clone())) }
    };
    // A song that was being sung and is listened to anew has no more to say: its generator is closed.
    let Some(mut parts) = parts else { return Ok(()) };
    while let Some(part) = until(cancel, parts.next()).await?? {
        learn(stage, p, &part)?;
        changed(stage, p, cancel).await?;
    }
    Ok(())
}

/// New measurements; those of a song that is still being sung cover its beginning only.
fn learn(stage: &Rc<RefCell<Stage>>, p: &Shared, part: &Object) -> Result<(), Stop> {
    let clock = now(stage);
    let mut p = p.borrow_mut();
    let p = &mut *p;
    let learnt = p.synced().learn(part, clock);
    p.share();
    if let Some(beats) = part.get("beats") {
        p.beats = beats.as_object().cloned().unwrap_or_default();
        p.measured.cancel();
    }
    if part.contains_key("lyrics") {
        p.drop_taken();
    }
    learnt.map_err(fell)?;
    if p.rules.heard {
        p.heard.cancel();
    }
    Ok(())
}

/// Whatever has become known goes to the page, and the space is described for it.
async fn changed(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    p.borrow_mut().rules.divide().map_err(fell)?;
    lay(stage, p, None)?;
    let (describes, invites) = {
        let p = p.borrow();
        let all = p.rules.heard && p.rules.whole;
        (all && p.describing.is_none(), all && !p.rules.lines.is_empty() && p.inviting.is_none())
    };
    if describes {
        let task = beside!(stage, p, "describe", describe);
        p.borrow_mut().describing = task;
    }
    if invites {
        let task = beside!(stage, p, "invite", invite);
        p.borrow_mut().inviting = task;
    }
    translate(stage, p);
    tell_all(stage, p, cancel).await?;
    let p = p.borrow();
    if p.rules.heard {
        p.ready.cancel();
    }
    Ok(())
}

/// The words, which come only now: it may be prepared without them, or be on the stage already.
fn take(stage: &Rc<RefCell<Stage>>, p: &Shared, track: &Object) -> Result<(), Stop> {
    let anew = {
        let mut p = p.borrow_mut();
        let p = &mut *p;
        let done = p.task.as_ref().is_some_and(Task::is_done);
        let anew = p.synced().take(track, done);
        p.share();
        p.drop_taken();
        let anew = anew.map_err(fell)?;
        if anew && let Some(listening) = p.listening.take() {
            listening.cancel();
        }
        anew
    };
    if anew {
        let task = beside!(stage, p, "listen", listen);
        p.borrow_mut().listening = task;
    }
    Ok(())
}

// ------------------------------------------------------------------ the space

fn colours(p: &Performance) -> Result<(String, Vec<String>), Stop> {
    p.rules.colours(&p.concept.borrow().sheet).map_err(fell)
}

/// What a model has written of the journey, and of the scenes it has come to.
type Journeyed = (Object, BTreeMap<i64, Object>);

/// The scenes from now on: those that somebody has described, and by rule what nobody has. What has been seen or is built
/// already stays.
fn lay(stage: &Rc<RefCell<Stage>>, p: &Shared, described: Option<&Journeyed>) -> Result<(), Stop> {
    let described = described.filter(|(_, made)| !made.is_empty());
    let (parts, look, track, text, seed, sheet, clock) = {
        let mut p = p.borrow_mut();
        // what a model has written holds until one writes anew
        if described.is_none() && p.describing.is_some() {
            for scene in &p.rules.scenes {
                if value::truthy(key(scene, "told")?) {
                    return Ok(());
                }
            }
        }
        let clock = now(stage);
        let p = &mut *p;
        let parts = p.synced().scenes().map_err(fell)?;
        let of = |name| p.rules.track.get(name).map(value::str);
        let track = song_space::Track { title: of("title"), artist: of("artist") };
        let seed = song_space::track_seed(&track);
        (parts, Rc::clone(&p.look), track, p.rules.text.clone(), seed, p.concept.borrow().sheet.clone(), clock)
    };
    let hands = hands(stage);
    let genre = look.genre()?;
    let (rule, mut plans) = song_space::by_rule(&track, &parts, &sheet, Some(&genre), &text, &seed).map_err(|why| fell(why.into()))?;
    let written = match described.filter(|(journey, _)| !journey.is_empty()) {
        Some((journey, _)) => Journey::deserialize(Value::Object(journey.clone()))?,
        None => rule,
    };
    let kept: Vec<Object> = {
        let p = p.borrow();
        let mut kept = Vec::new();
        if p.session.is_some() {
            let soonest = p.rules.now(clock) + AHEAD_S;
            for scene in &p.rules.scenes {
                if value::number(key(scene, "t")?).ok_or_else(|| raised("TypeError"))? < soonest {
                    kept.push(scene.clone());
                }
            }
        }
        kept
    };
    let last = match kept.last() {
        Some(scene) => Some(value::number(key(scene, "t")?).ok_or_else(|| raised("TypeError"))?),
        None => None,
    };
    let told = written.scenes.unwrap_or_default();
    let mut coming = Vec::new();
    for (k, part) in parts.into_iter().enumerate() {
        if let Some(last) = last
            && part.t.ok_or_else(|| raised("KeyError"))? <= last + 1.0
        {
            continue;
        }
        let said = told.get(k).cloned().ok_or_else(|| raised("IndexError"))?;
        let made = described.and_then(|(_, made)| made.get(&i64::try_from(k).ok()?));
        let plan = match made {
            Some(made) => Plan::deserialize(Value::Object(made.clone()))?,
            None => plans.get_mut(k).map(std::mem::take).ok_or_else(|| raised("IndexError"))?,
        };
        coming.push((part, said, plan));
    }
    let before = kept.iter().map(|scene| Plan::deserialize(Value::Object(scene.clone()))).collect::<Result<Vec<_>, _>>()?;
    let had = before.len();
    let chained = hands.chain(stage, before, coming)?;
    let mut scenes = kept;
    for plan in chained.into_iter().skip(had) {
        let Value::Object(scene) = serde_json::to_value(plan)? else { return Err(raised("TypeError")) };
        scenes.push(scene);
    }
    p.borrow_mut().rules.scenes = scenes;
    Ok(())
}

fn next(stage: &Rc<RefCell<Stage>>, p: &Shared, parts: &[Scene]) -> Result<usize, Stop> {
    let clock = now(stage);
    p.borrow_mut().synced().next(parts, clock).map_err(fell)
}

/// A model describes the whole journey and then its scenes. On the stage it enters in two steps: as soon as the next two
/// scenes are there, and with all of them.
async fn describe(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let began = now(stage);
    let known = p.borrow().concept.borrow().known.clone();
    until(cancel, known.cancelled()).await?;
    let hands = hands(stage);
    let (parts, track, model, found, palette, sung) = {
        let p = p.borrow();
        let parts = p.rules.scenes().map_err(fell)?;
        let palette = colours(&p)?.1;
        (parts, p.rules.track.clone(), p.model.clone(), p.concept.borrow().found.clone(), palette, p.sung)
    };
    let values: Vec<Value> = parts.iter().map(serde_json::to_value).collect::<Result<_, _>>()?;
    let seen = if sung {
        None
    } else {
        let asked = Course { track: track.clone(), scenes: values.clone(), palette, model: model.clone(), found };
        match hands.course(stage, asked, cancel.clone()).await {
            Ok(seen) => seen,
            // the journey goes without the course of the video
            Err(Stop::Failed(why)) => {
                let why: String = why.to_string().chars().take(160).collect();
                sys::report(format_args!("performance: {}: its video was not seen: {why}", title_of(&track)));
                None
            }
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        }
    };
    let first = next(stage, p, &parts)?;
    let asked = {
        let past = stage.borrow().performances.past.iter().cloned().collect();
        let (look, about, text, ink, palette, wished) = {
            let p = p.borrow();
            let tempo = value::number(key(&p.beats, "tempo")?).ok_or_else(|| raised("TypeError"))?;
            let tempo = num::round(tempo).map_err(|_nan| raised("ValueError"))?;
            let duration = value::number(key(&p.beats, "duration")?).ok_or_else(|| raised("TypeError"))?;
            let about = format!("The song: {}, {tempo} BPM, {duration:.0} s", dumps(&Value::Object(p.song.clone())));
            let (ink, palette) = colours(&p)?;
            (Rc::clone(&p.look), about, p.rules.text.iter().cloned().collect(), ink, palette, wishes::asked(&looks(&p.wishes)))
        };
        let sheet = look.sheet()?;
        Described { about, scenes: values, text, sheet, ink, palette, seen, past, wishes: wished, model, first }
    };
    let mut told = hands.described(stage, asked, cancel);
    let mut last: Journeyed = Default::default();
    let mut entered = false;
    while let Some(described) = until(cancel, told.recv()).await? {
        last = described?;
        let k = next(stage, p, &parts)?;
        let two = [k, k.saturating_add(1)];
        let there = two.iter().filter(|k| **k < parts.len()).all(|k| i64::try_from(*k).is_ok_and(|k| last.1.contains_key(&k)));
        if p.borrow().session.is_some() && !entered && there {
            entered = true;
            lay(stage, p, Some(&last))?;
            tell_all(stage, p, cancel).await?;
        }
    }
    let title = title_of(&track);
    if last.1.is_empty() {
        sys::report(format_args!("performance: {title}: nobody has described it, it is staged by rule"));
        return Ok(());
    }
    lay(stage, p, Some(&last))?;
    let said = |name| last.0.get(name).map_or_else(String::new, value::str);
    let rule: String = said("rule").chars().take(200).collect();
    sys::report(format_args!(
        "performance: {title}: described in {:.1}s, {} of {} scenes from {first} on: {rule}",
        now(stage) - began,
        last.1.len(),
        parts.len()
    ));
    {
        let mut stage = stage.borrow_mut();
        let mut journey = String::new();
        write!(journey, "{} {}", said("rule"), said("world")).map_err(|_full| raised("MemoryError"))?;
        stage.performances.past.push_back(journey.chars().take(400).collect());
        let over = stage.performances.past.len().saturating_sub(PAST);
        stage.performances.past.drain(..over);
    }
    tell_all(stage, p, cancel).await
}

/// The colours and the hand of the song, as soon as they are known: what is not built yet stands in them, also without a
/// sheet.
async fn color(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let seen = p.borrow().concept.borrow().seen.clone();
    until(cancel, seen.cancelled()).await?;
    if !p.borrow().rules.scenes.is_empty() {
        lay(stage, p, None)?;
        tell_all(stage, p, cancel).await?;
    }
    Ok(())
}

// ------------------------------------------------------------------ what he wishes meanwhile

/// What he wants otherwise: words change where they stand, the space from where the camera will be in a moment.
fn wished(stage: &Rc<RefCell<Stage>>, p: &Shared, wanted: &Object) -> Result<(), Stop> {
    let (redo, translation, look) = {
        let mut p = p.borrow_mut();
        let p = &mut *p;
        let old = std::mem::replace(&mut p.wishes, wanted.clone());
        // it has not begun
        if p.listening.is_none() {
            return Ok(());
        }
        let translation = truthy(wanted, "translation") != truthy(&old, "translation");
        let redo = p.synced().wish(heeded(wanted)).map_err(fell)?;
        if translation && let Some(task) = p.translating.take() {
            task.cancel();
        }
        (redo, translation, Rc::clone(&p.look))
    };
    if translation {
        translate(stage, p);
    }
    look.restyle(looks(wanted))?;
    if redo.description {
        if let Some(task) = p.borrow_mut().describing.take() {
            task.cancel();
        }
        let task = beside!(stage, p, "describe", describe);
        p.borrow_mut().describing = task;
    }
    if p.borrow().over {
        return Err(raised("RuntimeError: TaskGroup is finished"));
    }
    beside!(stage, p, "tell", tell_all);
    Ok(())
}

fn translate(stage: &Rc<RefCell<Stage>>, p: &Shared) {
    {
        let p = p.borrow();
        if !truthy(&p.wishes, "translation") || p.rules.text.is_empty() || p.translating.is_some() {
            return;
        }
    }
    let task = beside!(stage, p, "translate", write_korean);
    p.borrow_mut().translating = task;
}

async fn write_korean(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let clock = now(stage);
    let (track, song, text, start) = {
        let p = p.borrow();
        let now = if p.session.is_some() { p.rules.now(clock) } else { 0.0 };
        let mut start = 0;
        for line in &p.rules.lines {
            if line.extra.get("end").and_then(value::number).ok_or_else(|| raised("KeyError"))? > now + 1.0 {
                start = line.n.ok_or_else(|| raised("KeyError"))?;
                break;
            }
        }
        (title_of(&p.rules.track), Value::Object(p.song.clone()), p.rules.text.clone(), start)
    };
    let written = async {
        let mut lines = translated(stage, track.clone(), song, text, start);
        while let Some(line) = until(cancel, lines.next()).await?? {
            let n = line.get("n").and_then(Value::as_i64).ok_or_else(|| raised("KeyError"))?;
            let korean = line.get("korean").and_then(Value::as_str).ok_or_else(|| raised("KeyError"))?;
            p.borrow_mut().rules.korean.insert(n, korean.to_owned());
            tell_all(stage, p, cancel).await?;
        }
        Ok::<(), Stop>(())
    };
    match written.await {
        // the song goes on without
        Err(Stop::Failed(why)) => sys::report(format_args!("wishes: {track}: no Korean lines: {why}")),
        other => return other,
    }
    Ok(())
}

/// The Korean for every foreign line, `{"n", "korean"}`, first for those from line `start` on; the whole song in one go, so
/// that it is of one piece (`translate`).
fn translated(stage: &Rc<RefCell<Stage>>, track: String, song: Value, text: Vec<(i64, String)>, start: i64) -> Gen {
    let stage = Rc::clone(stage);
    Gen::new(|give| async move { translating(&stage, &track, &song, &text, start, &give).await })
}

/// Tells every translator to stop when the lines are not wanted any more.
struct Stops(Vec<(String, Cancel)>);

impl Drop for Stops {
    fn drop(&mut self) {
        for (_, stop) in &self.0 {
            stop.cancel();
        }
    }
}

type Words = Queue<(String, Option<String>)>;

/// One translator starts; what it says goes to `heard`, and `None` when it is over.
fn speak(stage: &Rc<RefCell<Stage>>, stops: &mut Stops, model: &str, prompt: &str, heard: &Words) {
    let stop = Cancel::new();
    stops.0.push((model.to_owned(), stop.clone()));
    let models = hands(stage).models(stage);
    let (model, prompt, heard) = (model.to_owned(), prompt.to_owned(), heard.clone());
    stage.borrow().tasks.spawn("translator", |_| async move {
        let request =
            Request { model: &model, system: TRANSLATE, user: Value::String(prompt), max_tokens: 6000, effort: None, hurried: false };
        let (said, by) = (heard.clone(), model.clone());
        let call = models.stream(request, stop.clone(), move |event| {
            if let StreamEvent::Delta(part) = event {
                drop(said.put((by.clone(), Some(part)), WhenFull::Refuse));
            }
        });
        if let Err(why) = call.await {
            // What the Python does not catch ends its thread without a word: a reply that cannot be read.
            if matches!(why, velody_out::net::OutError::Decode(_)) {
                return Err(Stop::from(why));
            }
            if !stop.is_cancelled() {
                models.rest(&model, &why);
            }
        }
        drop(heard.put((model, None), WhenFull::Refuse));
        Ok(())
    });
}

async fn translating(
    stage: &Rc<RefCell<Stage>>,
    track: &str,
    song: &Value,
    text: &[(i64, String)],
    start: i64,
    give: &Give,
) -> Result<(), Stop> {
    let wanted = wishes::wanted(text, start).map_err(refused)?;
    if wanted.is_empty() {
        return Ok(());
    }
    let prompt = wishes::prompt(song, text, &wanted);
    let clock = stage.borrow().clock.clone();
    let began = clock.mono();
    let mut said: BTreeMap<String, String> = BTreeMap::new();
    let mut done: BTreeSet<i64> = BTreeSet::new();
    let mut korean_lines = 0_usize;

    let hands = hands(stage);
    let translators = hands.translators(stage)?;
    let models = hands.models(stage);
    // the ones in trouble last
    let mut line_up: Vec<&str> = translators.iter().map(String::as_str).collect();
    line_up.sort_by_key(|model| models.line_up(model).iter().position(|one| one == model) != Some(0));
    let heard: Words = Queue::unbounded();
    let mut spoken: BTreeMap<String, String> = BTreeMap::new();
    let (mut chosen, mut silent) = (None::<String>, 0_usize);
    let mut stops = Stops(Vec::new());
    speak(stage, &mut stops, line_up.first().copied().ok_or_else(|| raised("IndexError"))?, &prompt, &heard);
    'rows: loop {
        let (model, part) = if chosen.is_some() {
            heard.get().await
        } else {
            clock.timeout(RIVAL_S, heard.get()).await.unwrap_or_else(|_late| (String::new(), Some(String::new())))
        };
        if chosen.as_ref().is_some_and(|chosen| *chosen != model) {
            continue;
        }
        let ended = part.is_none();
        silent = silent.saturating_add(usize::from(ended));
        if chosen.is_none() && (ended || model.is_empty()) && stops.0.len() < line_up.len() {
            if let Some(next) = line_up.get(stops.0.len()) {
                speak(stage, &mut stops, next, &prompt, &heard);
            }
        } else if chosen.is_none() && silent == stops.0.len() {
            break;
        }
        if model.is_empty() {
            continue;
        }
        let rest = spoken.entry(model.clone()).or_default();
        rest.push_str(part.as_deref().unwrap_or("\n"));
        let at = rest.rfind('\n').map_or(0, |at| at.saturating_add(1));
        let rows: String = rest.drain(..at).collect();
        for row in rows.split('\n') {
            let Some((n, korean)) = wishes::row(row).map_err(refused)? else { continue };
            if chosen.is_none() {
                chosen = Some(model.clone());
                for (name, stop) in &stops.0 {
                    if *name != model {
                        stop.cancel();
                    }
                }
            }
            if !wanted.contains(&n) || done.contains(&n) {
                continue;
            }
            let line = text.iter().rev().find(|(had, _)| *had == n).map_or("", |(_, words)| words.as_str());
            // what is sung again reads the same again
            let korean = said.entry(wishes::sung_again(line).map_err(refused)?).or_insert(korean).clone();
            done.insert(n);
            let korean = if wishes::hangul(&korean).map_err(refused)? { korean } else { String::new() };
            if done.len() == 1 {
                sys::report(format_args!("wishes: {track}: first line in Korean after {:.1}s", clock.mono() - began));
            }
            if !korean.is_empty() {
                korean_lines = korean_lines.saturating_add(1);
                give.give(object([("n", n.into()), ("korean", korean.into())])).await;
            }
        }
        if ended && chosen.is_some() {
            break 'rows;
        }
    }
    sys::report(format_args!(
        "wishes: {track}: {} of {} lines in Korean in {:.1}s ({korean_lines} shown)",
        done.len(),
        wanted.len(),
        clock.mono() - began
    ));
    Ok(())
}

// ------------------------------------------------------------------ the page

/// The song, its space and its lines, as far as the page does not have them yet.
async fn tell_all(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let turn = {
        let p = p.borrow();
        // without a screen of its own yet; it is told everything when it gets one
        if p.session.is_none() || p.moment == 0 {
            return Ok(());
        }
        p.telling.enter()
    };
    let _turn = until(cancel, turn).await?;
    tell_music(stage, p, cancel).await?;
    tell_gateway(stage, p, cancel).await?;
    let space = {
        let mut p = p.borrow_mut();
        let (ink, palette) = colours(&p)?;
        let away = p.away()?;
        let of = object([
            ("id", key(&p.rules.track, "id")?.clone()),
            ("ink", ink.into()),
            ("palette", palette.into()),
            ("large", key(&p.wishes, "size")?.clone()),
            ("away", away.into()),
            ("scenes", p.rules.scenes.iter().cloned().map(Value::Object).collect()),
        ]);
        object([("type", "data".into()), ("key", "space".into()), ("value", Value::Object(of))])
    };
    tell_once(stage, p, "space", space, cancel).await?;
    tell_own(stage, p, cancel).await?;
    let waits = {
        let p = p.borrow();
        p.sculpting.is_none() && next_own(&p).is_some()
    };
    if waits {
        let stage = Rc::clone(stage);
        let task = child(p, "sculpt", |p, cancel| async move { sculpt(&stage, &p, &cancel).await });
        p.borrow_mut().sculpting = task;
    }
    let cues = cue_list(p)?;
    let gone: Vec<String> = p
        .borrow()
        .told
        .keys()
        .filter(|name| *name != "space" && *name != "music" && *name != "made" && !cues.iter().any(|(had, _)| had == *name))
        .cloned()
        .collect();
    let patterns = CUES.as_ref().map_err(|why| Stop::Failed(why.as_str().into()))?;
    let cue_message = |xml: String| object([("type", "cue".into()), ("stream", "song".into()), ("seq", 0.into()), ("xml", xml.into())]);
    let all = cues.iter().map(|(name, cue)| (name.as_str(), cue.as_str())).chain(gone.iter().map(|name| (name.as_str(), "")));
    for (name, cue) in all {
        {
            let mut p = p.borrow_mut();
            if p.told.get(name).and_then(Value::as_str).unwrap_or("") == cue {
                continue;
            }
            p.told.insert(name.to_owned(), cue.into());
        }
        if cue.is_empty() {
            send(stage, p, cue_message(format!("<cue op=\"remove\" id=\"{name}\"></cue>")), cancel).await?;
            continue;
        }
        let line = if name == "title" {
            TITLE.to_owned()
        } else {
            let said = cues::attr(patterns, cue, "line").map_err(Stop::from)?.filter(|said| !said.is_empty());
            said.unwrap_or_else(|| {
                let name = name.get(1..).unwrap_or_default();
                name.strip_suffix("-ko").unwrap_or(name).to_owned()
            })
        };
        let with = |cue: &str, name: &str, value: &str| {
            cues::with_attr(patterns, cue, name, value).map_err(Stop::from)?.ok_or_else(|| raised("TypeError"))
        };
        let named = with(&with(cue, "id", name)?, "line", &line)?;
        let (ready, shapes) = until(cancel, hands(stage).letters(stage, named)).await??;
        // they go first
        if let Some(Value::Object(shapes)) = shapes {
            send(stage, p, shapes, cancel).await?;
        }
        send(stage, p, cue_message(ready), cancel).await?;
    }
    Ok(())
}

/// Every line that is sung, with its Korean, and the title where there is time for it: name -> cue.
fn cue_list(p: &Shared) -> Result<Vec<(String, String)>, Stop> {
    let look = Rc::clone(&p.borrow().look);
    let sheet = look.sheet()?;
    let patterns = CUES.as_ref().map_err(|why| Stop::Failed(why.as_str().into()))?;
    p.borrow_mut().synced().cues(patterns, &sheet).map_err(fell)
}

/// When he is wanted to sing, and what: then his words are no request.
async fn tell_gateway(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let (withdraw, invite) = {
        let mut p = p.borrow_mut();
        let p = &mut *p;
        let session = p.session.as_ref().ok_or_else(|| raised("AttributeError"))?;
        let device = session.borrow().device.clone();
        let sing = |id: Value| object([("type", "sing".into()), ("device", device.as_ref().into()), ("track_id", id)]);
        let along = match &p.rules.along {
            Some(along) => Some((along, serde_json::to_value(along)?)),
            None => None,
        };
        let withdraw = (p.invited.is_some() && along.is_none()).then(|| {
            p.invited = None;
            sing("".into())
        });
        let invite = match along {
            Some((along, as_said)) if p.invited.as_ref() != Some(&as_said) => {
                p.invited = Some(as_said);
                let mut message = sing(key(&p.rules.track, "id")?.clone());
                let told = sing_along::told(along, &p.rules.text).map_err(|why| fell(why.into()))?;
                if let Value::Object(told) = serde_json::to_value(told)? {
                    message.extend(told);
                }
                Some(message)
            }
            _ => None,
        };
        (withdraw, invite)
    };
    for message in [withdraw, invite].into_iter().flatten() {
        hands(stage).tell(stage, message, cancel.clone()).await?;
    }
    Ok(())
}

/// A message that the page does not have yet.
/// A song's own things that are made into 3D. The maker takes one at a time, so a question of his waits for one only.
const OWN_THINGS: usize = 3;

/// The next great thing of a scene that neither the store nor the library has: it is drawn from simple shapes.
fn next_own(p: &Performance) -> Option<String> {
    if p.tried.len() >= OWN_THINGS {
        return None;
    }
    let library = crate::simready::catalog();
    p.rules
        .scenes
        .iter()
        .filter_map(|scene| scene.get("set")?.get(0)?.get("form")?.as_str())
        .find(|name| !p.tried.contains(*name) && !song_space::in_store(name) && library.is_none_or(|library| library.prop(name).is_none()))
        .map(str::to_owned)
}

/// Makes them while the song goes on; the page puts each in the drawn one's place when it is there.
async fn sculpt(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    loop {
        let Some(name) = next_own(&p.borrow()) else { break };
        p.borrow_mut().tried.insert(name.clone());
        let hands = hands(stage);
        if let Some(key) = hands.sculpt(stage, name.clone(), cancel.clone()).await? {
            p.borrow_mut().own.insert(name, key.into());
            tell_own(stage, p, cancel).await?;
        }
    }
    p.borrow_mut().sculpting = None;
    Ok(())
}

async fn sculpted(stage: &Rc<RefCell<Stage>>, name: &str, cancel: &Cancel) -> Result<Option<String>, Stop> {
    let words = name.replace(['-', '_'], " ");
    let photos = crate::finder::photos::photos(stage, words, String::new(), 1, true, false, cancel).await?;
    let Some(photo) = photos.first().and_then(|photo| photo.get("key")).and_then(Value::as_str) else { return Ok(None) };
    let (studio, finder) = (crate::painter::studio(stage), crate::finder::photos::for_solids(stage));
    let solids = stage.borrow().solids.clone();
    let key = match solids.order(&studio, &finder, photo).await {
        Ok(Some(key)) => key,
        Ok(None) => return Ok(None),
        Err(why) => {
            sys::report(format_args!("performance: {name} stays drawn: {why}"));
            return Ok(None);
        }
    };
    if let Some(mut job) = solids.job(&studio.places.materials.join(&key)) {
        let made = until(cancel, job.wait_for(Option::is_some)).await?.is_ok_and(|end| matches!(*end, Some(Ok(()))));
        if !made {
            return Ok(None);
        }
    }
    Ok(Some(key))
}

async fn tell_own(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let own = p.borrow().own.clone();
    if own.is_empty() {
        return Ok(());
    }
    let message = object([("type", "data".into()), ("key", "made".into()), ("value", object([("made", Value::Object(own))]).into())]);
    tell_once(stage, p, "made", message, cancel).await
}

async fn tell_once(stage: &Rc<RefCell<Stage>>, p: &Shared, name: &str, message: Object, cancel: &Cancel) -> Result<(), Stop> {
    let message = Value::Object(message);
    let said = dumps(&message);
    {
        let mut p = p.borrow_mut();
        if p.session.is_none() || p.told.get(name).and_then(Value::as_str) == Some(&said) {
            return Ok(());
        }
        p.told.insert(name.to_owned(), said.into());
    }
    let Value::Object(message) = message else { return Ok(()) };
    send(stage, p, message, cancel).await
}

async fn send(stage: &Rc<RefCell<Stage>>, p: &Shared, message: Object, cancel: &Cancel) -> Result<(), Stop> {
    let (session, moment) = {
        let p = p.borrow();
        (p.session.clone().ok_or_else(|| raised("AttributeError"))?, p.moment)
    };
    hands(stage).send(stage, &session, message, Some(moment), cancel.clone()).await?;
    Ok(())
}

/// Which dances suit the song, and its signature move. The page makes the choreography from it, and has one without it.
async fn choreograph(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let (heard, known) = {
        let p = p.borrow();
        (p.heard.clone(), p.concept.borrow().known.clone())
    };
    until(cancel, heard.cancelled()).await?;
    until(cancel, known.cancelled()).await?;
    let asked = {
        let p = p.borrow();
        if p.rules.sections.is_empty() {
            return Ok(());
        }
        let sections = p.rules.sections.iter().map(serde_json::to_value).collect::<Result<_, _>>()?;
        let beats = (!p.beats.is_empty()).then(|| Value::Object(p.beats.clone()));
        (p.rules.track.clone(), sections, p.rules.text.iter().cloned().collect(), p.concept.borrow().sheet.clone(), beats)
    };
    let (track, sections, text, sheet, beats) = asked;
    let plan = hands(stage).plan(stage, track, sections, text, sheet, beats, cancel.clone()).await?;
    p.borrow_mut().dance = plan;
    tell_dance(stage, p, cancel).await
}

/// The point choreography that people know this song for, from a video of it. Nothing of the song waits for this.
async fn learn_dance(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let track = {
        let p = p.borrow();
        // nobody has danced it yet
        if p.sung || !truthy(&p.rules.track, "video") {
            return Ok(());
        }
        p.rules.track.clone()
    };
    let heard: dance::Heard = {
        let (stage, p) = (Rc::clone(stage), Rc::clone(p));
        Box::pin(async move {
            let (measured, heard, tasted) = {
                let p = p.borrow();
                (p.measured.clone(), p.heard.clone(), p.tasted.clone())
            };
            measured.cancelled().await;
            let clock = stage.borrow().clock.clone();
            let both = async {
                heard.cancelled().await;
                tasted.cancelled().await;
            };
            // without them it is learned all the same
            drop(clock.timeout(HEARD_S, both).await);
            let (track, sheet) = {
                let p = p.borrow();
                (p.rules.track.clone(), p.concept.borrow().sheet.clone())
            };
            if !hands(&stage).is_danced(&stage, &track, &sheet).map_err(NoDance::Stop)? {
                return Err(NoDance::Unlearned("it is no dance song".to_owned()));
            }
            let audio = match track.get("path").filter(|path| value::truthy(path)) {
                Some(path) => PathBuf::from(value::str(path)),
                None => {
                    let id = value::str(key(&track, "id").map_err(NoDance::Stop)?);
                    // Python fetches in a thread, which goes on when the dance is no longer wanted
                    let fetched = thread(&stage.borrow().tasks, hands(&stage).recording(&stage, id));
                    fetched.await.map_err(|_gone| NoDance::Stop(raised("the thread is gone")))?.map_err(NoDance::Stop)?
                }
            };
            let p = p.borrow();
            let lines =
                p.rules.lines.iter().map(serde_json::to_value).collect::<Result<_, _>>().map_err(|why| NoDance::Stop(why.into()))?;
            Ok(Song { audio, beats: p.beats.clone(), lines })
        })
    };
    let playing = {
        let p = Rc::clone(p);
        Box::new(move || p.borrow().session.is_some())
    };
    let title = title_of(&track);
    let mut points = hands(stage).dance_of(stage, track, heard, playing, cancel);
    while let Some(point) = until(cancel, points.recv()).await? {
        match point {
            Ok(point) => {
                p.borrow_mut().point = Some(point);
                tell_dance(stage, p, cancel).await?;
            }
            Err(NoDance::Unlearned(why)) => {
                sys::report(format_args!("performance: {title}: no point choreography: {why}"));
                break;
            }
            Err(NoDance::Stop(stop)) => return Err(stop),
        }
    }
    Ok(())
}

/// What she dances. Every dance song has a point: the real one, or until it is known (or if nobody shows it) one made for
/// this song.
async fn tell_dance(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let (track, mut plan, point, sheet) = {
        let p = p.borrow();
        (p.rules.track.clone(), p.dance.clone(), p.point.clone(), p.concept.borrow().sheet.clone())
    };
    let danced = if hands(stage).is_danced(stage, &track, &sheet)? {
        match point.filter(|point| !point.is_empty()).map(Value::Object).or_else(|| plan.get("point").filter(|v| value::truthy(v)).cloned())
        {
            Some(point) => point,
            None => Value::Object(hands(stage).made(stage, &track, &plan)?),
        }
    } else {
        Value::Null
    };
    plan.insert("point".to_owned(), danced);
    let message = {
        let mut p = p.borrow_mut();
        // a whole dance is some 300 KB; what is sent before it has a screen reaches nobody
        if p.moment == 0 || p.pointed.as_ref() == Some(&plan) {
            return Ok(());
        }
        let point = plan.get("point");
        if p.pointed.as_ref().is_none_or(|had| point != had.get("point")) {
            let what = point.and_then(Value::as_object).filter(|point| !point.is_empty()).map_or_else(
                || "none".to_owned(),
                |point| {
                    let said = |name| point.get(name).map_or_else(String::new, value::str);
                    let full = point.get("full").filter(|full| value::truthy(full)).and_then(|full| full.get("from"));
                    let full = full.map_or_else(String::new, |from| format!(", all of it from count {} on", value::str(from)));
                    format!("{}, {}{full}", said("kind"), said("name"))
                },
            );
            sys::report(format_args!("performance: {}: point choreography: {what}", title_of(&p.rules.track)));
        }
        p.pointed = Some(plan.clone());
        object([("type", "dance".into()), ("id", key(&p.rules.track, "id")?.clone()), ("plan", Value::Object(plan))])
    };
    send(stage, p, message, cancel).await
}

/// Whether she wants him to sing along at the climax, and where. It comes into the song only while the camera is far from it.
async fn invite(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let known = p.borrow().concept.borrow().known.clone();
    until(cancel, known.cancelled()).await?;
    let (track, lines, beats, sheet) = {
        let p = p.borrow();
        let lines: Vec<Value> = p.rules.lines.iter().map(serde_json::to_value).collect::<Result<_, _>>()?;
        (p.rules.track.clone(), lines, Value::Object(p.beats.clone()), p.concept.borrow().sheet.clone())
    };
    let chosen = hands(stage).choose_moment(stage, track, lines, beats, sheet, cancel.clone()).await?;
    let chosen = chosen.filter(value::truthy).map(Choice::deserialize).transpose()?;
    let clock = now(stage);
    {
        let mut p = p.borrow_mut();
        let p = &mut *p;
        let moment = match &p.rules.beats {
            Some(beats) => sing_along::fit(chosen.as_ref(), p.rules.lines.clone(), beats.clone()).map_err(|why| fell(why.into()))?,
            None => None,
        };
        let Some(moment) = moment else { return Ok(()) };
        if !p.troupe.is_empty() || !p.away()?.is_empty() {
            return Ok(());
        }
        let from = moment.from.ok_or_else(|| raised("KeyError"))?;
        if p.session.is_some() && from < p.rules.now(clock) + 2.0 * AHEAD_S {
            return Ok(());
        }
        told_to_sing(&title_of(&p.rules.track), &moment)?;
        p.rules.along = Some(moment);
    }
    tell_all(stage, p, cancel).await
}

fn told_to_sing(title: &str, moment: &Moment) -> Result<(), Stop> {
    let turns = moment.turns.as_ref().ok_or_else(|| raised("KeyError"))?;
    let at = turns.first().and_then(|turn| turn.t).ok_or_else(|| raised("KeyError"))?;
    let words = moment.words.as_deref().ok_or_else(|| raised("KeyError"))?;
    sys::report(format_args!("performance: {title}: he is to sing \"{words}\" from {at:.1} s on, {} times", turns.len()));
    Ok(())
}

async fn sleeve(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let covered = p.borrow().concept.borrow().covered.clone();
    until(cancel, covered.cancelled()).await?;
    let turn = {
        let p = p.borrow();
        if p.concept.borrow().sleeve.is_empty() || p.session.is_none() || p.moment == 0 {
            return Ok(());
        }
        p.telling.enter()
    };
    let _turn = until(cancel, turn).await?;
    tell_music(stage, p, cancel).await
}

async fn tell_music(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let message = {
        let p = p.borrow();
        // its measurements follow in a moment
        let beats = if p.beats.is_empty() {
            match songs::unheard(&p.rules.track, &[])?.remove("beats") {
                Some(Value::Object(beats)) => beats,
                _ => return Err(raised("TypeError")),
            }
        } else {
            p.beats.clone()
        };
        let track = &p.rules.track;
        let mut of = object([("id", key(track, "id")?.clone())]);
        of.extend(p.song.clone());
        of.extend(p.concept.borrow().sleeve.clone());
        of.insert("radio".to_owned(), truthy(track, "radio").into());
        of.insert("tempo".to_owned(), key(&beats, "tempo")?.clone());
        of.insert("duration".to_owned(), key(&beats, "duration")?.clone());
        of.insert("url".to_owned(), key(track, "url")?.clone());
        of.insert("beats".to_owned(), Value::Object(beats));
        of.insert("lyrics".to_owned(), serde_json::to_value(&p.rules.lines)?);
        of.insert("along".to_owned(), serde_json::to_value(&p.rules.along)?);
        if let Some(taste) = track.get("taste") {
            of.insert("taste".to_owned(), taste.clone());
        }
        if !p.troupe.is_empty() {
            of.insert("troupe".to_owned(), p.troupe.clone().into());
        }
        object([("type", "data".into()), ("key", "music".into()), ("value", Value::Object(of))])
    };
    tell_once(stage, p, "music", message, cancel).await
}

/// What kind of music it is, as soon as it can be heard. Nothing of the song waits for this.
async fn taste(stage: &Rc<RefCell<Stage>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let (sung, measured) = {
        let p = p.borrow();
        (p.sung, p.measured.clone())
    };
    if sung {
        until(cancel, measured.cancelled()).await?;
    }
    let beats = {
        let p = Rc::clone(p);
        Box::pin(async move {
            measured.cancelled().await;
            p.borrow().beats.clone()
        })
    };
    let track = {
        let p = Rc::clone(p);
        Box::new(move || p.borrow().rules.track.clone())
    };
    let singing = if sung { p.borrow().listening.clone() } else { None };
    let mut told = hands(stage).taste_of(stage, track, beats, singing, cancel);
    while let Some(taste) = until(cancel, told.recv()).await? {
        let taste = taste?;
        let message = {
            let mut p = p.borrow_mut();
            p.tasted_as(&taste);
            match &p.session {
                Some(_) => {
                    let mut of = object([("id", key(&p.rules.track, "id")?.clone())]);
                    of.extend(taste);
                    Some(object([("type", "data".into()), ("key", "taste".into()), ("value", Value::Object(of))]))
                }
                None => None,
            }
        };
        if let Some(message) = message {
            send(stage, p, message, cancel).await?;
        }
        let first = {
            let p = p.borrow();
            let first = !p.tasted.is_cancelled();
            p.tasted.cancel();
            first
        };
        if first {
            tell_dance(stage, p, cancel).await?;
        }
    }
    p.borrow().tasted.cancel();
    Ok(())
}

// ------------------------------------------------------------------ on the stage

/// The group that was approved for this very recording: its mark, and the messages that bring its package. Nothing for any
/// other song: she dances it alone.
async fn troupe(stage: &Rc<RefCell<Stage>>, track: Object, cancel: &Cancel) -> Result<(String, Vec<Object>), Stop> {
    let Some(package) = until(cancel, hands(stage).playable(stage, track)).await?? else { return Ok((String::new(), Vec::new())) };
    let text = num::json_dumps(&package, false, true, false);
    let mut mark = String::new();
    for byte in Sha1::digest(text.as_bytes()).iter().take(8) {
        write!(mark, "{byte:02x}").map_err(|_full| raised("MemoryError"))?;
    }
    let mut pieces = Vec::new();
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let at = rest.char_indices().nth(PIECE).map_or(rest.len(), |(at, _)| at);
        let (piece, after) = rest.split_at(at);
        pieces.push(piece);
        rest = after;
    }
    let of = pieces.len();
    let messages = pieces
        .into_iter()
        .enumerate()
        .map(|(n, text)| {
            let value = json!({"mark": mark, "n": n, "of": of, "text": text});
            object([("type", "data".into()), ("key", format!("troupe {n}").into()), ("value", value)])
        })
        .collect();
    Ok((mark, messages))
}

/// From here on the page's clock runs.
async fn go_on_stage(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let device = {
        let mut screen = session.borrow_mut();
        let mut p = p.borrow_mut();
        if !screen.rules.hello.is_empty() {
            p.hello.clone_from(&screen.rules.hello);
        }
        screen.rules.screen.clear();
        // the music stands still until the page says that it plays
        p.session = Some(Rc::clone(session));
        screen.device.clone()
    };
    let wanted = wishes_of(stage, &device)?;
    if wanted != p.borrow().wishes {
        wished(stage, p, &wanted)?;
    }
    let (whole, track) = {
        let p = p.borrow();
        (p.rules.whole, p.rules.track.clone())
    };
    let pieces = if whole {
        // a prepared edition may have been withdrawn
        let (mark, pieces) = troupe(stage, track, cancel).await?;
        p.borrow_mut().troupe = mark;
        pieces
    } else {
        Vec::new()
    };
    {
        let mut p = p.borrow_mut();
        if !p.troupe.is_empty() || !p.away()?.is_empty() {
            p.rules.along = None;
        }
    }
    let message = object([("type", "moment".into())]);
    let moment = hands(stage).send(stage, session, message, None, cancel.clone()).await?;
    let turn = {
        let mut p = p.borrow_mut();
        p.moment = moment;
        p.telling.enter()
    };
    {
        // all of the group is there before the song that names it, and never again
        let _turn = until(cancel, turn).await?;
        for piece in pieces {
            send(stage, p, piece, cancel).await?;
        }
    }
    tell_dance(stage, p, cancel).await?;
    let model = p.borrow().model.clone();
    let stream = |state: &str| object([("type", "stream".into()), ("id", "song".into()), ("state", state.into())]);
    let mut start = stream("start");
    start.insert("model".to_owned(), model.into());
    send(stage, p, start, cancel).await?;
    if p.borrow().rules.scenes.is_empty() {
        lay(stage, p, None)?;
    }
    tell_all(stage, p, cancel).await?;
    send(stage, p, object([("type", "play".into())]), cancel).await?;
    let task = p.borrow().task.clone();
    if let Some(task) = task {
        // whoever is cancelled while waiting for a task cancels it
        if until(cancel, task.done()).await.is_err() {
            task.cancel();
            task.done().await;
            return Err(Stop::Cancelled);
        }
    }
    if p.borrow().forgotten {
        return Err(Stop::Cancelled);
    }
    send(stage, p, stream("end"), cancel).await
}

// ------------------------------------------------------------------ what others call

fn known_as(stage: &Rc<RefCell<Stage>>, id: &Value) -> Option<Shared> {
    stage.borrow().performances.known.iter().find(|(had, _)| had == id).map(|(_, p)| Rc::clone(p))
}

fn all_known(stage: &Rc<RefCell<Stage>>) -> Vec<Shared> {
    stage.borrow().performances.known.iter().map(|(_, p)| Rc::clone(p)).collect()
}

fn performance_of(stage: &Rc<RefCell<Stage>>, track: Object, hello: Object, model: String, singing: Option<Gen>) -> Result<Shared, Stop> {
    let id = key(&track, "id")?.clone();
    let mut had = known_as(stage, &id);
    // another model has been chosen since it was prepared
    if let Some(p) = had.take_if(|p| {
        let p = p.borrow();
        p.session.is_none() && p.model != model
    }) {
        forget(stage, &p);
    }
    let fresh = had.as_ref().is_none_or(|p| {
        let p = p.borrow();
        p.task.as_ref().is_some_and(Task::is_done) || p.session.is_some()
    });
    let p = match had.filter(|_| !fresh) {
        Some(p) => {
            if !truthy(&track, "lyrics_late") {
                late_lyrics(stage, &track);
            }
            p
        }
        None => {
            let p = new_performance(stage, track, hello, model, singing)?;
            let mut stage = stage.borrow_mut();
            match stage.performances.known.iter_mut().find(|(had, _)| *had == id) {
                Some((_, old)) => *old = Rc::clone(&p),
                None => stage.performances.known.push((id, Rc::clone(&p))),
            }
            p
        }
    };
    let waiting: Vec<Shared> = all_known(stage).into_iter().filter(|q| q.borrow().session.is_none() && !Rc::ptr_eq(q, &p)).collect();
    for old in waiting.iter().take(waiting.len().saturating_sub(1)) {
        forget(stage, old);
    }
    Ok(p)
}

/// The words of a song that was sent without them. Whatever is not performed any more does not need them.
pub(crate) fn late_lyrics(stage: &Rc<RefCell<Stage>>, track: &Object) {
    let taken = key(track, "id").and_then(|id| known_as(stage, id).map_or(Ok(()), |p| take(stage, &p, track)));
    // It is called on the side of whatever brought them, which goes on.
    if let Err(Stop::Failed(why)) = taken {
        sys::report(format_args!("performance: late lyrics: {why}"));
    }
}

/// What he asks of the songs; it holds until he takes it back, and what is `away` (or `back`) as long as this song does.
/// Returns what cannot be done, for her to say.
pub(crate) fn wish(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, asked: &Object) -> Result<Vec<String>, Stop> {
    let device = session.borrow().device.clone();
    let usual = truthy(asked, "usual");
    let held = if usual { wishes::usual() } else { wishes_of(stage, &device)? };
    let (held, mut cannot) = wishes::add(held, asked).map_err(refused)?;
    let wanted = keep_wishes(stage, &device, held)?;
    // never his words
    sys::report(format_args!("performance: he wishes: {} things, {} of them cannot be", asked.len(), cannot.len()));
    let on = all_known(stage).into_iter().find(|p| {
        let p = p.borrow();
        p.session.as_ref().is_some_and(|of| Rc::ptr_eq(of, session)) && p.task.as_ref().is_some_and(|task| !task.is_done())
    });
    if usual {
        session.borrow_mut().away.clear();
    }
    match on {
        None => cannot.push("지금 화면에 노래 무대가 없어서 보이는 것은 그대로다".to_owned()),
        Some(p) if truthy(asked, "away") || truthy(asked, "back") => {
            let id = value::str(key(&p.borrow().rules.track, "id")?);
            let (back, away) = (names(asked, "back")?, names(asked, "away")?);
            let mut off = session.borrow().away.get(&id).cloned().unwrap_or_default();
            off.retain(|what| !back.contains(what));
            off.extend(away);
            session.borrow_mut().away = BTreeMap::from([(id, off)]);
        }
        Some(_) => {}
    }
    tell_wishes(stage, session, &wanted)?;
    Ok(cannot)
}

/// He has the screen cleared: nothing of what he has wished for the looks is left either.
pub(crate) fn start_anew(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) -> Result<(), Stop> {
    let device = {
        let mut screen = session.borrow_mut();
        screen.away.clear();
        screen.device.clone()
    };
    // The translation is no look, and stays.
    let mut left = wishes::usual();
    let translation = wishes_of(stage, &device)?.remove("translation").unwrap_or_default();
    left.insert("translation".to_owned(), translation);
    let left = keep_wishes(stage, &device, left)?;
    tell_wishes(stage, session, &left)
}

/// Whether a performance is of this screen: on it, or prepared for its device.
fn is_of(p: &Performance, device: &str) -> bool {
    p.hello.get("device").is_none_or(|of| of == device)
}

fn tell_wishes(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, wanted: &Object) -> Result<(), Stop> {
    let device = session.borrow().device.clone();
    for p in all_known(stage) {
        let heeds = {
            let p = p.borrow();
            p.task.as_ref().is_some_and(|task| !task.is_done())
                && match &p.session {
                    Some(of) => Rc::ptr_eq(of, session),
                    None => is_of(&p, &device),
                }
        };
        if heeds {
            wished(stage, &p, wanted)?;
        }
    }
    Ok(())
}

fn forget(stage: &Rc<RefCell<Stage>>, p: &Shared) {
    let id = {
        let mut p = p.borrow_mut();
        p.forgotten = true;
        if let Some(task) = &p.task {
            task.cancel();
        }
        // nobody else will use it
        if let Some(task) = &p.concept.borrow().task {
            task.cancel();
        }
        // its own end does this too, but not if it is dropped before it has begun
        p.ready.cancel();
        p.rules.track.get("id").cloned()
    };
    if let Some(id) = id {
        stage.borrow_mut().performances.known.retain(|(had, known)| !(*had == id && Rc::ptr_eq(known, p)));
    }
}

fn forget_others(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, but: Option<&Shared>) {
    let device = session.borrow().device.clone();
    for p in all_known(stage) {
        let drops = {
            let had = p.borrow();
            !but.is_some_and(|but| Rc::ptr_eq(but, &p)) && had.session.is_none() && is_of(&had, &device)
        };
        if drops {
            forget(stage, &p);
        }
    }
}

/// What was made for a play that did not come is not kept for a later one.
pub(crate) fn forget_prepared(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) {
    forget_others(stage, session, None);
}

/// Gets a song ready to be performed at once: heard, directed, its beginning written.
pub(crate) async fn prepare(stage: &Rc<RefCell<Stage>>, hello: Object, track: Object, model: String, cancel: &Cancel) -> Result<(), Stop> {
    let p = performance_of(stage, track, hello, model, None)?;
    let ready = p.borrow().ready.clone();
    if until(cancel, ready.cancelled()).await.is_err() {
        if p.borrow().session.is_none() {
            forget(stage, &p);
        }
        return Err(Stop::Cancelled);
    }
    Ok(())
}

/// Performs a track on a screen until it ends or is cancelled.
pub(crate) async fn perform(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    track: Object,
    model: String,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let hello = session.borrow().rules.hello.clone();
    let p = performance_of(stage, track, hello, model, None)?;
    forget_others(stage, session, Some(&p));
    on_stage(stage, session, &p, cancel).await
}

async fn on_stage(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, p: &Shared, cancel: &Cancel) -> Result<(), Stop> {
    let performed = go_on_stage(stage, session, p, cancel).await;
    forget(stage, p);
    performed
}

pub(crate) fn performs(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, track_id: &str) -> bool {
    known_as(stage, &track_id.into()).is_some_and(|p| p.borrow().session.as_ref().is_some_and(|of| Rc::ptr_eq(of, session)))
}

/// Where the page is in the song: `{"id", "t", "playing"}`. It raises on a message without them.
pub(crate) fn clock(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, message: &Object) -> Result<(), Stop> {
    let id = message.get("id").unwrap_or(&Value::Null);
    if id.is_array() || id.is_object() {
        return Err(raised("TypeError"));
    }
    let Some(p) = known_as(stage, id).filter(|p| p.borrow().session.as_ref().is_some_and(|of| Rc::ptr_eq(of, session))) else {
        return Ok(());
    };
    let at = key(message, "t")?;
    let at = match at.as_str() {
        Some(said) => num::float_of(said).map_err(|_bad| raised("ValueError"))?,
        None => value::number(at).ok_or_else(|| raised("TypeError"))?,
    };
    let playing = value::truthy(key(message, "playing")?);
    let clock = now(stage);
    p.borrow_mut().rules.clock(at, playing, clock);
    Ok(())
}

/// Writes, sings and performs a new song. It is directed while it is being sung, and begins long before its end is. He may
/// ask for other things meanwhile: they are on the screen until the song is ready and they are drawn.
pub(crate) async fn sing(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    wish: String,
    model: String,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let asked = session.borrow().answers.clone();
    // it takes as long to get ready as the song to be written
    if let Err(Stop::Cancelled) = songs::wake(stage, cancel).await {
        return Err(Stop::Cancelled);
    }
    let song = songs::write_song(stage, wish.clone(), model.clone(), cancel).await?;
    let track = songs::new_track(stage, &song)?;
    let style = key(&song, "style")?.clone();
    let sung = Rc::new(RefCell::new(track.clone()));
    let singing = songs::sing(stage, song.clone(), Rc::clone(&sung));
    let mut own = track.clone();
    own.insert("style".to_owned(), style.clone());
    own.insert("_sung".to_owned(), true.into());
    let hello = session.borrow().rules.hello.clone();
    let p = performance_of(stage, own, hello, model.clone(), Some(singing))?;
    let curtain = async {
        let same = {
            let now = &session.borrow().answers;
            now.len() == asked.len() && now.iter().zip(&asked).all(|(a, b)| Rc::ptr_eq(a, b))
        };
        if same {
            board::settle(session, None);
            let lines = key(&track, "lyrics")?.as_array().ok_or_else(|| raised("TypeError"))?;
            let first: Vec<Value> =
                lines.iter().take(4).map(|line| line.get("text").cloned().ok_or_else(|| raised("KeyError"))).collect::<Result<_, _>>()?;
            let new_song = object([("title", key(&song, "title")?.clone()), ("style", style), ("first_lines", first.into())]);
            let data = object([
                ("your_new_song", Value::Object(new_song)),
                ("moment", "You have just written this song and are about to sing it. It begins in a few seconds.".into()),
            ]);
            hands(stage).answer(stage, session, "overture", wish, data, model, "music")?;
        }
        let (heard, ready) = {
            let p = p.borrow();
            (p.heard.clone(), p.ready.clone())
        };
        until(cancel, heard.cancelled()).await?;
        if p.borrow().beats.is_empty() {
            return Err(Stop::Failed(format!("RuntimeError: {} was not sung", title_of(&song)).into()));
        }
        let clock = stage.borrow().clock.clone();
        if let Ok(waited) = clock.timeout(CURTAIN_S, until(cancel, ready.cancelled())).await {
            waited?;
        }
        loop {
            let drawn: Vec<Task> = session
                .borrow()
                .answers
                .iter()
                .filter_map(|answer| {
                    let answer = answer.borrow();
                    let rules: &answers::Answer = &answer.rules;
                    answer.task.clone().filter(|task| rules.id != "overture" && !task.is_done())
                })
                .collect();
            if drawn.is_empty() {
                break;
            }
            for task in drawn {
                until(cancel, task.done()).await?;
            }
        }
        hands(stage).leave(stage, session);
        let device = {
            let mut screen = session.borrow_mut();
            // from here on another question ends it
            screen.play = screen.making.clone();
            screen.device.clone()
        };
        let mut told = sung.borrow().clone();
        let lines = p
            .borrow()
            .rules
            .lines
            .iter()
            .map(|line| {
                let at = line.extra.get("t").and_then(value::number).ok_or_else(|| raised("KeyError"))?;
                let at = num::round(at * 1000.0).map_err(|_nan| raised("ValueError"))?;
                let at = i64::try_from(at).map_err(|_beyond| raised("OverflowError"))?;
                let words = line.text.clone().ok_or_else(|| raised("KeyError"))?;
                Ok(json!({"t_ms": at, "text": words}))
            })
            .collect::<Result<Vec<_>, Stop>>()?;
        told.insert("lyrics".to_owned(), lines.into());
        let message = object([("type", "song".into()), ("device", device.as_ref().into()), ("track", Value::Object(told))]);
        hands(stage).tell(stage, message, cancel.clone()).await
    };
    if let Err(stop) = curtain.await {
        forget(stage, &p);
        return Err(stop);
    }
    on_stage(stage, session, &p, cancel).await
}
