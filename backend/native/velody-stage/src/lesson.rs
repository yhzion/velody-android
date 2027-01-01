//! S13, lessons (`lesson.py`, `lesson_prompts.py`). The script, its checks and what stands on the board are the rules'
//! (`velody_logic::lesson`). Here are the writer and the second reader who are asked, the lessons that are put away, and one
//! lesson on one device as it is performed.

mod assembly;
#[cfg(test)]
mod course;

use crate::foresight::{self, Later};
use crate::models::{Models, Request};
use crate::state::{Session, Stage};
use crate::{board, models};
use serde_json::{Map, Number, Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use velody_logic::answer::reader::{Json, raw_decode};
use velody_logic::director::Object;
use velody_logic::figures::Fault;
use velody_logic::figures::value::Value as Drawing;
use velody_logic::lesson::{self as rules, Kept, Line, Screen, Script};
use velody_logic::phrases::Patterns;
use velody_logic::py::date::DateTime;
use velody_logic::py::{num, text, value};
use velody_logic::roles::Entry;
use velody_logic::sys;
use velody_out::net::{OutError, StreamEvent};
use velody_serve::{Cancel, Clock, Stop, until};

/// Sentences numbered 11 to 19 belong to the question of step 1.
const BRANCHES: i64 = 10;
/// Longer than this nobody reads.
const READ_S: f64 = 60.0;
/// So often a lesson with faults goes back to its author.
const MENDS: usize = 2;
/// So many lessons that have passed the check are kept, one file each.
const KEEP: usize = 40;
const WRITING: (&str, &str) = ("writing", "설명을 쓰고 있어요.");
const CHECKING: (&str, &str) = ("checking", "다 썼고, 틀린 데가 없는지 확인하고 있어요.");
const MENDING: (&str, &str) = ("mending", "확인하다 고칠 데가 나와서 고치고 있어요.");
const NOT_NOW: &str = "지금은 설명을 준비할 수 없어요. 짧은 답이라도 필요하시면 말씀해 주세요.";
const DONT_KNOW: &str = "이건 제가 찾은 자료만으로는 틀림없이 설명해 드릴 수가 없어요. 잘못 알려 드리느니 모른다고 말씀드릴게요.";
const WRITER: &str = include_str!("lesson/writer.txt");
/// For a writer that does not think before it writes.
const PLAN: &str = include_str!("lesson/plan.txt");
const READER: &str = include_str!("lesson/reader.txt");

/// What a lesson asks of the screen and of other slices; a judge plays it.
pub(crate) trait Hands {
    fn send(
        &self,
        stage: &Rc<RefCell<Stage>>,
        session: &Rc<RefCell<Session>>,
        message: Object,
        of: Option<i64>,
        cancel: Cancel,
    ) -> Later<Result<i64, Stop>>;
    fn tell(&self, stage: &Rc<RefCell<Stage>>, message: Object, cancel: Cancel) -> Later<Result<(), Stop>>;
    fn leave(&self, stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>);
    fn record(&self, stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, model: &str);
    fn models(&self, stage: &Rc<RefCell<Stage>>) -> Models;
    /// Who writes lessons and reads them again, and then those who stand in for him, in order. Whoever writes it, a lesson that
    /// does not pass the check is none.
    fn authors(&self, stage: &Rc<RefCell<Stage>>) -> Result<Vec<Entry>, Stop>;
}

struct Director;

impl Hands for Director {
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

    fn record(&self, stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, model: &str) {
        board::record(stage, session, "lesson", model);
    }

    fn models(&self, stage: &Rc<RefCell<Stage>>) -> Models {
        let stage = stage.borrow();
        models::Models::new(stage.models.clone(), stage.clock.clone(), &stage.config.chat_url)
    }

    fn authors(&self, stage: &Rc<RefCell<Stage>>) -> Result<Vec<Entry>, Stop> {
        let file = stage.borrow().config.scripts.join("../model_roles.json");
        let roles = velody_out::roles::Roles::new(Arc::new(foresight::chooser()), file);
        roles.entries("lesson").map_err(|why| Stop::Failed(why.message.into()))
    }
}

/// One lesson on one device (`Lecture`). The device's screen is handed to each of its methods.
pub(crate) struct Lecture {
    /// The id of its request.
    pub req: Value,
    /// It has the screen for its board.
    pub begun: bool,
    /// Nothing more of it is said.
    pub over: bool,
    /// The stream it is drawn in.
    sid: String,
    script: Option<Rc<Drawn>>,
    ask: String,
    model: String,
    /// The number of its screen: nothing of it comes on a later one.
    moment: Option<i64>,
    /// What she has said to his answers.
    tried: BTreeSet<i64>,
    hands: Rc<dyn Hands>,
}

/// The facts of the lesson's question, looked up beside its writing.
pub(crate) type Facts = Pin<Box<dyn Future<Output = Result<Object, Stop>>>>;

/// What the writer has sent, carried out: what is left of [`Script`] to be shown, put away and checked again. It is made
/// off the loop, as the stage has other screens to serve meanwhile.
struct Drawn {
    raw: Object,
    facts: String,
    size: (i64, i64),
    articulated: bool,
    steps: Vec<Object>,
    lines: BTreeMap<i64, Line>,
    faults: Vec<(i64, String)>,
    truths: BTreeMap<i64, Option<f64>>,
    svg: String,
    /// Step -> what happens on the board in it.
    acts: Value,
    /// Every step as somebody hears and sees it, for the second reader.
    told: Result<Vec<String>, &'static str>,
}

/// Why a lesson, or a part of it, did not come about: as Python's exceptions are told apart.
#[derive(Debug)]
enum Raised {
    Cancelled,
    /// She does not know; the text is what she says about it.
    Unknown(String),
    Timeout,
    Value(String),
    /// The line to the model was lost.
    Connection(String),
    /// The model turned it down.
    Runtime(String),
    /// The provider's own filter turned it down.
    Declined(String),
    Other(String),
}

impl Raised {
    fn kind(&self) -> &'static str {
        match self {
            Self::Cancelled => "CancelledError",
            Self::Unknown(_) => "Unknown",
            Self::Timeout => "TimeoutError",
            Self::Value(_) => "ValueError",
            Self::Connection(_) => "ConnectionError",
            Self::Runtime(_) => "RuntimeError",
            Self::Declined(_) => "Declined",
            Self::Other(_) => "Exception",
        }
    }
}

impl From<Stop> for Raised {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Cancelled => Self::Cancelled,
            Stop::Failed(why) => Self::Other(why.to_string()),
        }
    }
}

impl From<Raised> for Stop {
    fn from(why: Raised) -> Self {
        match why {
            Raised::Cancelled => Self::Cancelled,
            Raised::Unknown(_) | Raised::Timeout => Self::Failed(why.kind().into()),
            Raised::Value(said) | Raised::Connection(said) | Raised::Runtime(said) | Raised::Declined(said) | Raised::Other(said) => {
                Self::Failed(said.into())
            }
        }
    }
}

impl From<rules::Error> for Raised {
    fn from(why: rules::Error) -> Self {
        match why {
            rules::Error::Value => Self::Value("ValueError".into()),
            rules::Error::Key => Self::Other("KeyError".into()),
            rules::Error::Type => Self::Other("TypeError".into()),
            rules::Error::Division => Self::Other("ZeroDivisionError".into()),
            // `figures.Wrong` is a `ValueError`.
            rules::Error::Fault(Fault::Wrong(said)) => Self::Value(said),
            rules::Error::Fault(Fault::Other("ValueError", said)) => Self::Value(said),
            rules::Error::Fault(Fault::Other(kind, _)) => Self::Other(kind.into()),
        }
    }
}

/// A value of the board as `json.dumps` writes it.
fn written(value: &Drawing) -> Value {
    match value {
        Drawing::None | Drawing::Shape(_) => Value::Null,
        Drawing::Bool(yes) => Value::Bool(*yes),
        Drawing::Int(n) => i64::try_from(*n).map_or_else(|_beyond| json!(*n as f64), |n| json!(n)),
        Drawing::Huge(n) => n.parse::<f64>().ok().and_then(Number::from_f64).map_or(Value::Null, Value::Number),
        Drawing::Float(x) => json!(x),
        Drawing::Str(words) => Value::String(words.to_string()),
        Drawing::Point(p) => json!([p.x, p.y]),
        Drawing::List(list) => list.items.iter().map(written).collect(),
    }
}

impl Drawn {
    fn of(raw: Object, facts: String, size: (i64, i64)) -> Result<Self, rules::Error> {
        if raw.contains_key("parts") {
            return assembly::draw(raw, facts, size);
        }
        let script = Script::new(raw, facts, size)?;
        let told = script.told().map_err(|why| if matches!(why, rules::Error::Type) { "TypeError" } else { "KeyError" });
        let acts: Object = script.acts.iter().map(|(step, acts)| (step.to_string(), acts.iter().map(written).collect::<Value>())).collect();
        let Script { raw, facts, size, steps, lines, faults, truths, svg, .. } = script;
        Ok(Self { raw, facts, size, steps, lines, faults, truths, svg, acts: Value::Object(acts), told, articulated: false })
    }

    fn said(&self, n: i64) -> Result<&str, Raised> {
        self.lines.get(&n).map(|line| line.say.as_str()).ok_or_else(|| Raised::Other("KeyError".into()))
    }
}

async fn draw(raw: Object, facts: String, size: (i64, i64), cancel: &Cancel) -> Result<Rc<Drawn>, Raised> {
    let drawn = until(cancel, sys::blocking(move || Drawn::of(raw, facts, size))).await.map_err(Stop::from)?;
    Ok(Rc::new(drawn.map_err(|_gone| Raised::Other("the thread is gone".into()))??))
}

fn attribute() -> Raised {
    Raised::Other("AttributeError".into())
}

/// What `for … in found.get(name, [])` walks, where every one of it is then asked for a part of itself.
fn listed(of: Option<&Value>) -> Result<&[Value], Raised> {
    match of {
        None => Ok(&[]),
        Some(Value::Array(list)) => Ok(list),
        Some(Value::String(words)) if words.is_empty() => Ok(&[]),
        Some(Value::Object(fields)) if fields.is_empty() => Ok(&[]),
        Some(Value::String(_) | Value::Object(_)) => Err(attribute()),
        Some(Value::Null | Value::Bool(_) | Value::Number(_)) => Err(Raised::Other("TypeError".into())),
    }
}

/// What was looked up, piece by piece, each under a name that a step can rest on (`lesson_prompts.sources`).
fn sources(facts: &Object) -> Result<Vec<String>, Raised> {
    const SEARCHED: [&str; 3] = ["web", "encyclopedia", "encyclopedia_en"];
    const NOT_SOURCES: [&str; 6] = ["now", "asked", "not_found", "pending", "materials", "goods"];
    let mut rows = Vec::new();
    for key in SEARCHED {
        let Some(found) = facts.get(key).filter(|found| value::truthy(found)) else { continue };
        let found = found.as_object().ok_or_else(attribute)?;
        if key == "web" {
            for fact in listed(found.get("facts"))? {
                let fact = fact.as_object().ok_or_else(attribute)?;
                let parts: Vec<String> = ["what", "value", "at", "source"]
                    .iter()
                    .filter_map(|part| fact.get(*part).filter(|v| value::truthy(v)).map(value::str))
                    .collect();
                rows.push(parts.join(" "));
            }
            for step in listed(found.get("steps"))?.iter().filter(|step| value::truthy(step)) {
                let fields = step.as_object().ok_or_else(attribute)?;
                rows.push(value::str(fields.get("step").filter(|v| value::truthy(v)).unwrap_or(step)));
            }
        } else {
            let part = |name: &str, otherwise: &str| found.get(name).map_or_else(|| otherwise.to_owned(), value::str);
            rows.push(format!("{}, {}: {}", part("source", key), part("title", ""), part("text", "")));
        }
    }
    for (key, found) in facts {
        if value::truthy(found) && !SEARCHED.contains(&key.as_str()) && !NOT_SOURCES.contains(&key.as_str()) {
            rows.push(format!("{key}: {}", value::str(found)));
        }
    }
    Ok(rows.into_iter().enumerate().map(|(n, row)| format!("S{}. {row}", n.saturating_add(1))).collect())
}

fn write_prompt(ask: &str, rows: &[String], before: &[String]) -> String {
    let rows = rows.join("\n\n");
    let other = if before.is_empty() {
        String::new()
    } else {
        format!(
            "\n\n# He has had this lesson already\n{}\nHe wants to understand it in another way: take another example and another argument, not the same steps in other words.",
            before.join("\n")
        )
    };
    let found = if rows.is_empty() { "Nothing was found." } else { &rows };
    format!("He said: \"{ask}\"\n\n# Sources\n{found}{other}")
}

fn mend_prompt(faults: &[String]) -> String {
    let listed: Vec<String> = faults.iter().map(|fault| format!("- {fault}")).collect();
    format!(
        "This lesson was checked. These things are wrong with it:\n{}\n\nSend the whole lesson once more, with these mended and everything else as good as it was. One JSON object, nothing else.",
        listed.join("\n")
    )
}

fn read_prompt(ask: &str, rows: &[String], steps: &[String]) -> String {
    format!("{}\n\n# The lesson\n{}", write_prompt(ask, rows, &[]), steps.join("\n\n"))
}

fn writer(plans: bool) -> String {
    WRITER.replace("{PLAN}", if plans { PLAN } else { "" })
}

fn plain(json: Json) -> Value {
    match json {
        Json::Null => Value::Null,
        Json::Bool(yes) => Value::Bool(yes),
        Json::Int(n) => n.into(),
        Json::Big(n) => n.parse::<u64>().map_or_else(|_beyond| json!(n.parse::<f64>().ok()), Value::from),
        Json::Float(x) => Number::from_f64(x).map_or(Value::Null, Value::Number),
        Json::Text(words) => Value::String(words),
        Json::List(list) => list.into_iter().map(plain).collect(),
        Json::Object(fields) => Value::Object(fields.into_iter().map(|(name, value)| (name, plain(value))).collect()),
    }
}

/// The folder of the lessons that are put away.
fn kept_folder(stage: &Rc<RefCell<Stage>>) -> PathBuf {
    stage.borrow().config.data.join("lessons")
}

/// Writes one and lets the oldest go.
fn put_away(folder: &Path, key: &str, put: &Kept) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let text = num::json_dumps(&serde_json::to_value(put)?, false, false, false);
    sys::replace_file_unsynced(&folder.join(format!("{key}.json")), 0o666, text.as_bytes())?;
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        let name = entry?.file_name();
        if name.as_encoded_bytes().ends_with(b".json") {
            names.push(name);
        }
    }
    names.sort();
    let old = names.len().saturating_sub(KEEP);
    for name in names.iter().take(old) {
        fs::remove_file(folder.join(name))?;
    }
    Ok(())
}

/// Puts a lesson that is right away for the next time he asks; returns its key.
async fn keep(stage: &Rc<RefCell<Stage>>, ask: String, script: &Drawn, model: String, cancel: &Cancel) -> Result<String, Raised> {
    let folder = kept_folder(stage);
    let wall = stage.borrow().clock.wall();
    let now = DateTime::from_timestamp(wall).map_err(|why| Raised::Value(why.py_exception().into()))?;
    let (key, put) = rules::keep(ask, script.facts.clone(), script.raw.clone(), model, now)?;
    let name = key.clone();
    until(cancel, sys::blocking(move || put_away(&folder, &name, &put)))
        .await
        .map_err(Stop::from)?
        .map_err(|_gone| Raised::Other("the thread is gone".into()))?
        .map_err(|why| Raised::Other(why.to_string()))?;
    Ok(key)
}

/// A lesson that was put away, drawn for this screen.
async fn kept(stage: &Rc<RefCell<Stage>>, key: &Value, size: (i64, i64), cancel: &Cancel) -> Result<Option<Rc<Drawn>>, Raised> {
    let Value::String(key) = key else { return Err(Raised::Other("TypeError".into())) };
    let file = kept_folder(stage).join(format!("{}.json", rules::kept_key(key)));
    let read = sys::blocking(move || -> Result<Option<Drawn>, Raised> {
        let gone = |kind: &str| {
            sys::report(format_args!("lesson: no kept lesson: {kind}"));
            Ok(None)
        };
        let Ok(put) = fs::read_to_string(file) else { return gone("OSError") };
        let Ok(put) = serde_json::from_str::<Value>(&put) else { return gone("ValueError") };
        let Value::Object(mut put) = put else { return Err(Raised::Other("TypeError".into())) };
        let (Some(script), Some(facts)) = (put.remove("script"), put.remove("facts")) else { return gone("KeyError") };
        let Value::String(facts) = facts else { return Err(Raised::Other("TypeError".into())) };
        let Value::Object(script) = script else { return Err(attribute()) };
        match Drawn::of(script, facts, size) {
            Ok(drawn) => Ok(Some(drawn)),
            Err(rules::Error::Key) => gone("KeyError"),
            Err(why) => {
                let why = Raised::from(why);
                if matches!(why, Raised::Value(_)) { gone("ValueError") } else { Err(why) }
            }
        }
    });
    let drawn = until(cancel, read).await.map_err(Stop::from)?.map_err(|_gone| Raised::Other("the thread is gone".into()))??;
    Ok(drawn.map(Rc::new))
}

/// One lesson at work: its screen, and who waits.
struct Course<'a> {
    stage: &'a Rc<RefCell<Stage>>,
    session: &'a Rc<RefCell<Session>>,
    lecture: &'a Rc<RefCell<Lecture>>,
    cancel: &'a Cancel,
}

impl Course<'_> {
    fn hands(&self) -> Rc<dyn Hands> {
        Rc::clone(&self.lecture.borrow().hands)
    }

    fn clock(&self) -> Clock {
        self.stage.borrow().clock.clone()
    }

    fn hello(&self) -> Object {
        self.session.borrow().rules.hello.clone()
    }

    fn screen(&self) -> Result<Screen, Raised> {
        serde_json::from_value(Value::Object(self.hello())).map_err(|_odd| Raised::Other("TypeError".into()))
    }

    fn board_size(&self) -> Result<(i64, i64), Raised> {
        Ok(rules::board_size(self.screen()?)?)
    }

    fn is_mine(&self) -> bool {
        self.session.borrow().lecture.as_ref().is_some_and(|lecture| Rc::ptr_eq(lecture, self.lecture))
    }

    fn script(&self) -> Result<Rc<Drawn>, Raised> {
        self.lecture.borrow().script.clone().ok_or_else(attribute)
    }

    async fn send(&self, message: Value, of: Option<i64>) -> Result<i64, Stop> {
        let Value::Object(message) = message else { return Err(foresight::raised("TypeError")) };
        self.hands().send(self.stage, self.session, message, of, self.cancel.clone()).await
    }

    fn sid(&self) -> String {
        self.lecture.borrow().sid.clone()
    }

    /// Something of this lesson on its own screen.
    async fn on_board(&self, message: Value) -> Result<(), Stop> {
        let moment = self.lecture.borrow().moment;
        self.send(message, moment).await.map(drop)
    }

    async fn put(&self, cue: &str) -> Result<(), Stop> {
        self.on_board(json!({"type": "cue", "stream": self.sid(), "xml": cue})).await
    }

    /// To the voice: what becomes of this lesson.
    async fn tell(&self, what: Vec<(&str, Value)>) -> Result<(), Stop> {
        let mut message = Map::new();
        message.insert("type".into(), "lesson".into());
        message.insert("id".into(), self.lecture.borrow().req.clone());
        message.extend(what.into_iter().map(|(name, value)| (name.to_owned(), value)));
        self.hands().tell(self.stage, message, self.cancel.clone()).await
    }

    /// Her words under the empty board, if he still sees her at it.
    async fn words(&self, words: &str) -> Result<(), Raised> {
        if self.is_mine()
            && !self.lecture.borrow().begun
            && let Some(cue) = rules::opening(self.screen()?, words).pop()
        {
            self.put(&cue).await?;
        }
        Ok(())
    }

    /// How far it is: for the voice, and on the screen.
    async fn news(&self, (what, say): (&str, &str)) -> Result<(), Raised> {
        self.words(say).await?;
        Ok(self.tell(vec![("news", what.into()), ("say", say.into())]).await?)
    }

    /// The same beside the writing, which does not wait for it.
    fn news_beside(&self, stage_of_it: (&'static str, &'static str)) {
        let (stage, session, lecture) = (Rc::clone(self.stage), Rc::clone(self.session), Rc::clone(self.lecture));
        self.session.borrow().tasks.spawn("lesson news", |cancel| async move {
            let course = Course { stage: &stage, session: &session, lecture: &lecture, cancel: &cancel };
            Ok(course.news(stage_of_it).await?)
        });
    }

    async fn takes_screen(&self) -> Result<(), Stop> {
        self.session.borrow_mut().resting = false;
        let moment = self.send(json!({"type": "moment"}), None).await?;
        self.lecture.borrow_mut().moment = Some(moment);
        let ask = self.lecture.borrow().ask.clone();
        let moment = self.lecture.borrow().moment;
        self.send(json!({"type": "say", "text": ask}), moment).await?;
        let (model, moment) = {
            let lecture = self.lecture.borrow();
            (lecture.model.clone(), lecture.moment)
        };
        self.send(json!({"type": "stream", "id": self.sid(), "state": "start", "model": model}), moment).await.map(drop)
    }

    async fn ready(&self, key: Value) -> Result<(), Stop> {
        let script = self.script()?;
        let ask = self.lecture.borrow().ask.clone();
        let title = script.raw.get("title").filter(|title| value::truthy(title)).map_or(ask, value::str);
        let title: String = title.chars().take(40).collect();
        let watched = self.session.borrow_mut().rules().watched();
        let mut steps = Vec::with_capacity(script.steps.len());
        for (k, step) in (1_i64..).zip(&script.steps) {
            let n = k.saturating_mul(BRANCHES);
            let mut one = Map::new();
            one.insert("n".into(), n.into());
            one.insert("say".into(), script.said(n)?.into());
            if let Some(choices) = rules::question(step).map_err(Raised::from)? {
                one.insert("ask".into(), choices.into());
            }
            steps.push(Value::Object(one));
        }
        self.tell(vec![("key", key), ("title", title.into()), ("watched", watched.into()), ("steps", steps.into())]).await
    }

    /// The one who is asked first.
    fn author(&self) -> Result<Entry, Stop> {
        self.hands().authors(self.stage)?.into_iter().next().ok_or_else(|| foresight::raised("KeyError"))
    }

    /// This model once, to its end or for `limit` seconds at most.
    async fn ask_once(&self, who: &Entry, system: &str, user: &str, limit: f64) -> Result<String, Raised> {
        let hands = self.hands();
        let missing = || Raised::Other("KeyError".into());
        let timeout = who.timeout.ok_or_else(missing)?;
        let effort = who.reasoning_effort.clone().ok_or_else(missing)?;
        let models = hands.models(self.stage);
        let stop = Cancel::new();
        // The thread that reads it is told to stop on every way out, and ends with its next line.
        let _stopped = stop.clone().drop_guard();
        let heard = Rc::<RefCell<String>>::default();
        let into = Rc::clone(&heard);
        let request =
            Request { model: &who.model, system, user: Value::from(user), max_tokens: 24000, effort: Some(&effort), hurried: false };
        let call = models.stream(request, stop, move |event| {
            if let StreamEvent::Delta(text) = event {
                into.borrow_mut().push_str(&text);
            }
        });
        let said = foresight::thread(&self.session.borrow().tasks, call);
        let limit = if timeout < limit { timeout } else { limit };
        let ended = self.clock().timeout(limit, until(self.cancel, said)).await.map_err(|_late| Raised::Timeout)?;
        let ended = ended.map_err(Stop::from)?.map_err(|_gone| Raised::Other("the thread is gone".into()))?;
        match ended {
            Ok(()) => Ok(heard.take()),
            Err(why) => {
                let said = why.to_string();
                Err(match why {
                    OutError::Declined(_) => Raised::Declined(said),
                    OutError::ModelRefused { .. } | OutError::Refused(_) | OutError::HttpStatus { .. } => Raised::Runtime(said),
                    OutError::Decode(_) => Raised::Value(said),
                    OutError::Network(_)
                    | OutError::Timeout(_)
                    | OutError::Incomplete(_)
                    | OutError::CutShort(_)
                    | OutError::TooLarge(_)
                    | OutError::Tls(_) => Raised::Connection(format!("{} was lost: {said}", who.model)),
                    OutError::Forbidden(_) => Raised::Other(said),
                })
            }
        }
    }

    /// What this model answers, as an object. When the line is lost the same one is asked once more.
    async fn answer(&self, who: &Entry, system: &str, user: &str, limit: f64) -> Result<Object, Raised> {
        let said = match self.ask_once(who, system, user, limit).await {
            Err(Raised::Connection(why)) => {
                sys::report(format_args!("lesson: {why}; once more"));
                self.ask_once(who, system, user, limit).await?
            }
            other => other?,
        };
        // Some go on writing after it.
        let from = said.find('{').unwrap_or(0);
        let (read, _) = raw_decode(said.get(from..).unwrap_or_default(), false).ok_or_else(|| Raised::Value("JSONDecodeError".into()))?;
        let Value::Object(read) = plain(read) else { return Err(Raised::Value("no object".into())) };
        Ok(read)
    }

    /// The first answer of the author or of those who stand in for him, and the model that gave it. What a provider's filter
    /// declines is an answer: nobody else is asked.
    async fn say(&self, system: &str, user: &str, limit: f64) -> Result<(Object, String), Raised> {
        let mut failed = None;
        for who in self.hands().authors(self.stage)? {
            match self.answer(&who, system, user, limit).await {
                Ok(read) => return Ok((read, who.model)),
                Err(why @ (Raised::Timeout | Raised::Value(_) | Raised::Connection(_) | Raised::Runtime(_))) => {
                    sys::report(format_args!("lesson: {} gave no answer: {}", who.model, why.kind()));
                    failed = Some(why);
                }
                Err(why) => return Err(why),
            }
        }
        Err(failed.unwrap_or_else(|| Raised::Connection("no lesson model is available".into())))
    }

    /// What a second reader finds wrong, who sees only the sources, the sentences and the measured board.
    async fn read(&self, ask: &str, rows: &[String], script: &Drawn) -> Result<(Vec<(i64, String)>, bool), Raised> {
        let told = script.told.as_ref().map_err(|kind| Raised::Other((*kind).to_owned()))?;
        let user = read_prompt(ask, rows, told);
        match self.verdict(&user, script.steps.len()).await {
            Err(why @ (Raised::Timeout | Raised::Value(_) | Raised::Connection(_) | Raised::Runtime(_) | Raised::Declined(_))) => {
                sys::report(format_args!("lesson: nobody has read the lesson, once more: {}", why.kind()));
                self.verdict(&user, script.steps.len()).await
            }
            other => other,
        }
    }

    async fn verdict(&self, user: &str, steps: usize) -> Result<(Vec<(i64, String)>, bool), Raised> {
        let (found, _) = self.say(READER, user, READ_S).await?;
        let incomplete = || Raised::Value("incomplete lesson review".into());
        let (Some(Value::Bool(heart)), Some(Value::Array(listed))) = (found.get("heart"), found.get("faults")) else {
            return Err(incomplete());
        };
        let mut faults = Vec::new();
        for fault in listed {
            let step = fault
                .get("step")
                .and_then(Value::as_i64)
                .filter(|step| usize::try_from(*step).is_ok_and(|step| (1..=steps).contains(&step)))
                .ok_or_else(|| Raised::Value("unknown lesson step in review".into()))?;
            let words = |name: &str| fault.get(name).and_then(Value::as_str).filter(|words| !text::strip(words).is_empty());
            let (Some(what), Some(why)) = (words("what"), words("why")) else {
                return Err(Raised::Value("incomplete lesson fault".into()));
            };
            faults.push((step, format!("\"{what}\": {why}")));
        }
        Ok((faults, *heart))
    }

    async fn author_board(&self, system: &str, user: &str) -> Result<Object, Raised> {
        let (raw, model) = self.say(system, user, f64::INFINITY).await?;
        self.lecture.borrow_mut().model = model;
        if let Some(cannot) = raw.get("cannot").filter(|cannot| value::truthy(cannot)) {
            static PATTERNS: LazyLock<Option<Patterns>> = LazyLock::new(|| Patterns::load().ok());
            let patterns = PATTERNS.as_ref().ok_or_else(|| Raised::Other("the patterns of speech".into()))?;
            return Err(Raised::Unknown(patterns.spoken(&value::str(cannot))));
        }
        Ok(raw)
    }

    /// The whole lesson, written and checked; `Unknown` when there is none that is right. `before`: the one he has had and
    /// wants in another way.
    async fn write(&self, ask: &str, facts: &Object, size: (i64, i64), before: Option<Rc<Drawn>>) -> Result<Rc<Drawn>, Raised> {
        let clock = self.clock();
        let began = clock.mono();
        let rows = sources(facts)?;
        let known = rows.iter().map(String::as_str).chain([ask]).collect::<Vec<_>>().join("\n");
        let mut had = Vec::new();
        if let Some(before) = before {
            for k in (1_i64..).take(before.steps.len()) {
                had.push(before.said(k.saturating_mul(BRANCHES))?.to_owned());
            }
        }
        let user = write_prompt(ask, &rows, &had);
        let effort = self.author()?.reasoning_effort.ok_or_else(|| Raised::Other("KeyError".into()))?;
        let mut system = writer(effort == "none");
        let mut diagram = None;
        if assembly::requested(ask, facts) {
            let raw = self.author_board(assembly::PROMPT, &user).await?;
            if raw.contains_key("parts") {
                match draw(raw, known.clone(), size, self.cancel).await {
                    Ok(script) => {
                        diagram = Some(script);
                        assembly::PROMPT.clone_into(&mut system);
                    }
                    Err(Raised::Value(_)) => sys::report(format_args!("lesson: invalid 3D lesson, trying the ordinary board")),
                    Err(why) => return Err(why),
                }
            }
        }
        let mut script = if let Some(script) = diagram {
            script
        } else {
            let raw = self.author_board(&system, &user).await?;
            if raw.contains_key("parts") {
                return Err(Raised::Value("unexpected 3D lesson".into()));
            }
            draw(raw, known.clone(), size, self.cancel).await?
        };
        sys::report(format_args!(
            "lesson: written in {:.1}s: {} steps, code finds {} faults",
            clock.mono() - began,
            script.steps.len(),
            script.faults.len()
        ));
        self.news_beside(CHECKING);
        let (mut faults, mut heart) = self.read(ask, &rows, &script).await?;
        for _ in 0..MENDS {
            if script.faults.is_empty() && faults.is_empty() {
                break;
            }
            self.news_beside(MENDING);
            let listed: Vec<String> = script
                .faults
                .iter()
                .chain(&faults)
                .map(|(k, why)| if *k == 0 { why.clone() } else { format!("step {k}: {why}") })
                .collect();
            let mended = async {
                let user = format!(
                    "{user}\n\nThis is what you wrote:\n{}\n\n{}",
                    num::json_dumps(&Value::Object(script.raw.clone()), false, false, false),
                    mend_prompt(&listed)
                );
                let (again, _) = self.say(&system, &user, f64::INFINITY).await?;
                if again.contains_key("parts") != script.articulated {
                    return Err(Raised::Value("the board type changed".into()));
                }
                draw(again, known.clone(), size, self.cancel).await
            };
            match mended.await {
                Ok(again) => {
                    if again.steps.len() >= 3 {
                        script = again;
                    }
                }
                Err(why @ (Raised::Timeout | Raised::Value(_))) => {
                    sys::report(format_args!("lesson: it was not mended: {}", why.kind()));
                    break;
                }
                Err(why) => return Err(why),
            }
            (faults, heart) = self.read(ask, &rows, &script).await?;
            sys::report(format_args!(
                "lesson: mended after {:.1}s: code finds {} faults, the reader {}",
                clock.mono() - began,
                script.faults.len(),
                faults.len()
            ));
        }
        let doubted = !faults.is_empty() || !heart;
        if script.articulated && (!script.faults.is_empty() || doubted) {
            return Err(Raised::Unknown(if doubted { DONT_KNOW } else { NOT_NOW }.into()));
        }
        // what is still wrong is left out
        for _ in 0..4 {
            let bad: BTreeSet<i64> = script.faults.iter().chain(&faults).map(|(k, _)| *k).filter(|k| *k != 0).collect();
            if bad.is_empty() {
                break;
            }
            let less = rules::without(&script.raw, &script.steps, &script.faults, &bad)?;
            script = draw(less, known.clone(), size, self.cancel).await?;
            faults.clear();
        }
        if !heart || script.steps.len() < 3 || script.faults.iter().any(|(k, _)| *k != 0) {
            return Err(Raised::Unknown(if doubted { DONT_KNOW } else { NOT_NOW }.into()));
        }
        sys::report(format_args!("lesson: ready after {:.1}s with {} steps", clock.mono() - began, script.steps.len()));
        Ok(script)
    }

    async fn saying(&self, message: &Object) -> Result<(), Raised> {
        if self.lecture.borrow().script.is_none() {
            return Ok(());
        }
        let over = message.get("done").is_some_and(value::truthy);
        self.lecture.borrow_mut().over = over;
        if over {
            return Ok(self.on_board(json!({"type": "saying", "stream": self.sid(), "done": true})).await?);
        }
        let get = |name: &str| message.get(name).ok_or_else(|| Raised::Other("KeyError".into()));
        let number = |of: &Value| value::number(of).ok_or_else(|| Raised::Other("TypeError".into()));
        let n = get("n")?;
        // What a dict cannot be asked for raises; a number that is none of its keys finds nothing.
        if matches!(n, Value::Array(_) | Value::Object(_)) {
            return Err(Raised::Other("TypeError".into()));
        }
        let key = value::number(n).filter(|x| x.fract() == 0.0).and_then(|x| num::round(x).ok()).and_then(|x| i64::try_from(x).ok());
        let script = self.script()?;
        let Some(said) = key.and_then(|key| script.lines.get(&key).map(|line| (key, line))) else { return Ok(()) };
        let (key, said) = said;
        let start = get("from")?;
        let to = get("to")?;
        let from = get("from")?;
        // `msg["from"] + 1`: a whole number stays one.
        let after = match value::int(from).and_then(|x| i64::try_from(x.saturating_add(1)).ok()) {
            Some(after) => Value::from(after),
            None => json!(number(from)? + 1.0),
        };
        let (start_at, to_at, after_at) = (number(start)?, number(to)?, number(&after)?);
        let (end, end_at) = if after_at > to_at { (after.clone(), after_at) } else { (to.clone(), to_at) };
        let lasts = get("lasts")?;
        // s for a character
        let each = number(lasts)? / (end_at - start_at);
        let rounded = |x: f64| num::round_to(x, 3).map(|x| json!(x)).map_err(|_beyond| Raised::Other("OverflowError".into()));
        let mut marks = Vec::new();
        for (at, name) in &said.marks {
            let at = *at as f64;
            if start_at <= at && at < end_at {
                marks.push(json!([rounded((at - start_at) * each)?, name]));
            }
        }
        if start_at == 0.0 && key.rem_euclid(BRANCHES) == 0 {
            self.put(r#"<cue op="remove" id="aside"></cue>"#).await?;
        }
        let wait = get("wait")?;
        let whole = rounded(each * said.say.chars().count() as f64)?;
        let mut names = Vec::with_capacity(said.marks.len());
        for (at, name) in &said.marks {
            names.push(json!([rounded(*at as f64 * each)?, name]));
        }
        Ok(self
            .on_board(json!({"type": "saying", "stream": self.sid(), "n": n, "from": start, "to": end, "wait": wait, "lasts": lasts,
                             "whole": whole, "marks": marks, "names": names}))
            .await?)
    }

    async fn answered(&self, n: i64, words: &str) -> Result<(), Raised> {
        static PATTERNS: LazyLock<Option<Patterns>> = LazyLock::new(|| Patterns::load().ok());
        let missing = || Raised::Other("KeyError".into());
        let script = self.script()?;
        if script.articulated {
            return Ok(());
        }
        let k = n.div_euclid(BRANCHES);
        // Python's index: what is below nothing counts from the end.
        let at = k.saturating_sub(1);
        let step = usize::try_from(at)
            .ok()
            .or_else(|| usize::try_from(at.unsigned_abs()).ok().and_then(|back| script.steps.len().checked_sub(back)))
            .and_then(|at| script.steps.get(at))
            .ok_or_else(|| Raised::Other("IndexError".into()))?;
        let ask = step.get("ask").ok_or_else(missing)?;
        let truth = *script.truths.get(&k).ok_or_else(missing)?;
        let mut his: Vec<f64> = rules::numbers(words)?.into_iter().map(|(x, _)| x).collect();
        if his.is_empty() {
            let patterns = PATTERNS.as_ref().ok_or_else(|| Raised::Other("the patterns of speech".into()))?;
            his = patterns.numbers_in(words).into_iter().map(|x| x as f64).collect();
        }
        his.sort_by(f64::total_cmp);
        his.dedup();
        let right = match truth {
            Some(truth) => his.iter().any(|x| (x - truth).abs() <= (0.005 * truth.abs()).max(1e-6)),
            None if his.is_empty() => false,
            None => return Err(Raised::Other("TypeError".into())),
        };
        let (mut verdict, mut branch) = ("else", 2_i64);
        if right {
            (verdict, branch) = ("right", 1);
        } else if let Some(last) = his.last().copied() {
            verdict = "wrong";
            let ask = ask.as_object().ok_or_else(attribute)?;
            'mistakes: for (i, mistake) in (3_i64..).zip(rules::mistakes(ask)?) {
                let answer = mistake.get("answer").map_or_else(|| "None".to_owned(), value::str);
                for x in &his {
                    if rules::agrees(&answer, *x)? {
                        branch = i;
                        break 'mistakes;
                    }
                }
            }
            if self.lecture.borrow().tried.contains(&n.saturating_add(branch)) {
                branch = 2;
            }
            let about = value::str(ask.get("about").ok_or_else(missing)?);
            let truth = truth.ok_or_else(|| Raised::Other("TypeError".into()))?;
            if let Some(cue) = rules::beside(&about, last, truth, self.screen()?)? {
                self.put(&cue).await?;
            }
        }
        let next = n.saturating_add(branch);
        self.lecture.borrow_mut().tried.insert(next);
        sys::report(format_args!("lesson: his answer is {verdict}"));
        let say = self.script()?.said(next)?.to_owned();
        Ok(self.tell(vec![("heard", n.into()), ("verdict", verdict.into()), ("steps", json!([{"n": next, "say": say}]))]).await?)
    }
}

impl Lecture {
    fn with(sid: String, req: Value, hands: Rc<dyn Hands>) -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            req,
            begun: false,
            over: false,
            sid,
            script: None,
            ask: String::new(),
            model: String::new(),
            moment: None,
            tried: BTreeSet::new(),
            hands,
        }))
    }
}

pub(crate) fn new(_stage: &Rc<RefCell<Stage>>, _session: &Rc<RefCell<Session>>, sid: String, req: Value) -> Rc<RefCell<Lecture>> {
    Lecture::with(sid, req, Rc::new(Director))
}

/// Gets it ready beside whatever else happens, and tells the voice. As long as nothing else is on the screen, he sees her at
/// it.
pub(crate) async fn prepare(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    lecture: &Rc<RefCell<Lecture>>,
    request: Object,
    ask: String,
    facts: Facts,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let course = Course { stage, session, lecture, cancel };
    let author = course.author()?;
    {
        let mut lecture = lecture.borrow_mut();
        lecture.ask.clone_from(&ask);
        lecture.model = author.model;
    }
    if let Some(key) = request.get("kept").filter(|key| value::truthy(key)) {
        let size = course.board_size()?;
        let script = kept(stage, key, size, cancel).await?;
        let found = script.is_some();
        lecture.borrow_mut().script = script;
        if !found {
            return course.tell(vec![("gone", key.clone())]).await;
        }
        return course.ready(key.clone()).await;
    }
    let singing = session.borrow_mut().rules().singing();
    if !singing {
        course.hands().leave(stage, session);
        session.borrow_mut().lecture = Some(Rc::clone(lecture));
        course.takes_screen().await?;
        let wait = value::str_or(request.get("wait"), "");
        for cue in rules::opening(course.screen()?, &wait) {
            course.put(&cue).await?;
        }
    }
    let written = async {
        let facts = until(cancel, facts).await.map_err(Stop::from)??;
        course.news(WRITING).await?;
        let size = course.board_size()?;
        let before = match request.get("before").filter(|key| value::truthy(key)) {
            Some(key) => kept(stage, key, course.board_size()?, cancel).await?,
            None => None,
        };
        course.write(&ask, &facts, size, before).await
    };
    match written.await {
        Ok(script) => {
            lecture.borrow_mut().script = Some(Rc::clone(&script));
            let model = lecture.borrow().model.clone();
            let key = keep(stage, ask, &script, model, cancel).await?;
            course.ready(key.into()).await
        }
        Err(Raised::Cancelled) => Err(Stop::Cancelled),
        // Whatever it was, he is waiting and has to know.
        Err(why) => {
            let said = if let Raised::Unknown(said) = why {
                said
            } else {
                sys::report(format_args!("lesson: none: {}", why.kind()));
                NOT_NOW.to_owned()
            };
            course.words(&said).await?;
            course.tell(vec![("cannot", said.into())]).await
        }
    }
}

/// The board goes up; from here on it follows her voice.
pub(crate) async fn begin(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    lecture: &Rc<RefCell<Lecture>>,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let course = Course { stage, session, lecture, cancel };
    if !course.is_mine() || !lecture.borrow().begun {
        let size = course.board_size()?;
        let script = course.script()?;
        // the phone has been folded or turned meanwhile
        if script.size != size {
            let again = draw(script.raw.clone(), script.facts.clone(), size, cancel).await?;
            lecture.borrow_mut().script = Some(again);
        }
        course.hands().leave(stage, session);
        session.borrow_mut().lecture = Some(Rc::clone(lecture));
        let model = {
            let mut lecture = lecture.borrow_mut();
            lecture.begun = true;
            lecture.over = false;
            lecture.model.clone()
        };
        course.hands().record(stage, session, &model);
        course.takes_screen().await?;
        let script = course.script()?;
        let cues = rules::cues(&script.raw, &script.lines, &script.svg, course.screen()?);
        for cue in std::iter::once(rules::SCENE).chain(cues.iter().map(String::as_str)) {
            course.put(cue).await?;
        }
        let acts = course.script()?.acts.clone();
        course.on_board(json!({"type": "lesson", "stream": course.sid(), "acts": acts})).await?;
    }
    course.tell(vec![("began", true.into())]).await
}

/// She says a piece of a line now: the board moves with it.
pub(crate) async fn saying(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    lecture: &Rc<RefCell<Lecture>>,
    message: Object,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let course = Course { stage, session, lecture, cancel };
    Ok(course.saying(&message).await?)
}

/// What she says to his answer. A wrong one is drawn beside the true one.
pub(crate) async fn answered(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    lecture: &Rc<RefCell<Lecture>>,
    n: i64,
    words: String,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let course = Course { stage, session, lecture, cancel };
    Ok(course.answered(n, &words).await?)
}
