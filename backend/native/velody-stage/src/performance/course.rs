//! The scenes of S6 and S7. `tests/scripts/songs.json` holds them and `songs.trace.json` what `stage/performance.py`,
//! `wishes.py` and `songs.py` asked, sent and kept in them, on a clock that was moved by hand. They are written by the judge
//! of the plan (`W3/servers/judge/stage_s6_s7`, `play.py`); here the Rust plays the same, in the same made-up world. With
//! `VELODY_JUDGE_FULL` nothing is shortened to a mark.
//! The joined scenes use the real Look, gateway, page, board and reply cards.

use super::{Hands, PAST, Play, PlayLook, Shared, clock, forget_prepared, late_lyrics, perform, performs, prepare, sing, start_anew, wish};
use crate::answer::Answer;
use crate::between::{Described, Scenes};
use crate::board;
use crate::concept::{Concept, Course};
use crate::config::Config;
use crate::dance::{self, NoDance};
use crate::foresight::{Later, raised};
use crate::models::Models;
use crate::songs::{self, Answered, Looked, Others, Proc, Start, Started, Tape as Writer};
use crate::state::{Session, Stage};
use regex::Regex;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::future::poll_fn;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::task::Poll;
use tokio::sync::mpsc;
use tokio::task::LocalSet;
use velody_logic::director::Object;
use velody_logic::music::lyrics::{Check, Line, Lyrics};
use velody_logic::point_dance;
use velody_logic::py::value;
use velody_logic::song_library::Track;
use velody_logic::song_space::{Nullable, Plan, Scene, Told};
use velody_logic::sys;
use velody_out::net::{ModelStreamReq, OutError, StreamEvent};
use velody_out::run::{CommandSpec, EnvSpec, Row};
use velody_serve::{Cancel, Clock, Parts, Queue, Stop, Task, TaskSet, WhenFull, until};
use velody_store::songs::Library;

static STAMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"20[0-9]{6}-[0-9]{6}").expect("a pattern"));
const BASE: f64 = 1000.0;
const WALL: f64 = 1_830_000_000.0;
/// A value whose canonical form is longer stands in a trace as its mark.
const BIG: usize = 140;

/// The same value in the same words on both sides.
fn canon(value: &Value) -> String {
    match value {
        Value::Null | Value::Bool(_) => value.to_string(),
        Value::Number(n) => format!("{:.3}", n.as_f64().expect("a number")),
        Value::String(_) => value.to_string(),
        Value::Array(list) => format!("[{}]", list.iter().map(canon).collect::<Vec<_>>().join(",")),
        Value::Object(fields) => {
            let mut names: Vec<&String> = fields.keys().collect();
            names.sort();
            let inside: Vec<String> =
                names.iter().map(|name| format!("{}:{}", Value::from(name.as_str()), canon(&fields[*name]))).collect();
            format!("{{{}}}", inside.join(","))
        }
    }
}

/// What happened, and when.
struct Trace {
    clock: Clock,
    /// What differs from run to run, and what stands for it.
    places: Vec<(String, &'static str)>,
    full: bool,
    on: Cell<bool>,
    entries: RefCell<Vec<Value>>,
}

impl Trace {
    fn plain(&self, value: Value) -> Value {
        match value {
            Value::String(mut text) => {
                for (at, name) in &self.places {
                    if text.contains(at.as_str()) {
                        text = text.replace(at.as_str(), name);
                    }
                }
                // the time of the machine where it stands, which is not the same everywhere
                Value::String(STAMP.replace_all(&text, "$$STAMP").into_owned())
            }
            Value::Array(list) => list.into_iter().map(|v| self.plain(v)).collect(),
            Value::Object(fields) => Value::Object(fields.into_iter().map(|(name, v)| (name, self.plain(v))).collect()),
            other @ (Value::Null | Value::Bool(_) | Value::Number(_)) => other,
        }
    }

    fn compact(&self, value: Value) -> Value {
        if self.full || !matches!(value, Value::Object(_) | Value::Array(_) | Value::String(_)) {
            return value;
        }
        let said = canon(&value);
        if said.chars().count() <= BIG {
            return value;
        }
        if let Value::Object(fields) = &value
            && (fields.contains_key("type") || fields.contains_key("value"))
            && let Value::Object(fields) = value
        {
            return Value::Object(fields.into_iter().map(|(name, v)| (name, self.compact(v))).collect());
        }
        let mark: String = Sha256::digest(said.as_bytes()).iter().take(5).map(|byte| format!("{byte:02x}")).collect();
        json!({"#": mark})
    }

    fn note(&self, what: Vec<Value>) {
        if self.on.get() {
            let at = ((self.clock.mono() - BASE) * 1000.0).round() / 1000.0;
            let mut line = vec![json!(at)];
            line.extend(what.into_iter().map(|v| self.compact(self.plain(v))));
            self.entries.borrow_mut().push(Value::Array(line));
        }
    }
}

/// A screen: its device, itself, and the number of the screen that it shows.
type Shown = (String, Rc<RefCell<Session>>, Rc<Cell<i64>>);

struct World {
    stage: Rc<RefCell<Stage>>,
    clock: Clock,
    trace: Trace,
    given: Value,
    room: PathBuf,
    ear: RefCell<VecDeque<Value>>,
    others: RefCell<VecDeque<Value>>,
    described: RefCell<Value>,
    translate: RefCell<Map<String, Value>>,
    write: RefCell<VecDeque<Value>>,
    singer: RefCell<VecDeque<Value>>,
    /// Scene, the clock's number of each screen.
    screens: RefCell<Vec<Shown>>,
    writing: Cell<bool>,
}

fn list(of: &Value) -> VecDeque<Value> {
    of.as_array().cloned().unwrap_or_default().into()
}

fn num(of: &Value) -> f64 {
    of.as_f64().unwrap_or_default()
}

fn text(of: &Value) -> String {
    of.as_str().expect("words").to_owned()
}

fn fields(of: Value) -> Object {
    let Value::Object(fields) = of else { panic!("no object: {of}") };
    fields
}

impl World {
    fn note(&self, what: Vec<Value>) {
        self.trace.note(what);
    }

    fn pop(queue: &RefCell<VecDeque<Value>>, otherwise: Value) -> Value {
        queue.borrow_mut().pop_front().unwrap_or(otherwise)
    }

    fn number_of(&self, session: &Rc<RefCell<Session>>) -> Rc<Cell<i64>> {
        Rc::clone(&self.screens.borrow().iter().find(|(_, had, _)| Rc::ptr_eq(had, session)).expect("a screen").2)
    }

    fn screen(&self, device: &str) -> Rc<RefCell<Session>> {
        if let Some((_, session, _)) = self.screens.borrow().iter().find(|(had, _, _)| had == device) {
            return Rc::clone(session);
        }
        let session = self.stage.borrow_mut().session(device);
        session.borrow_mut().rules.hello = fields(json!({"device": device, "w": 475, "h": 751}));
        self.screens.borrow_mut().push((device.to_owned(), Rc::clone(&session), Rc::default()));
        session
    }

    fn fake_answer(&self, id: &str, lasts: f64) -> Rc<RefCell<Answer>> {
        let answer = Rc::new(RefCell::new(Answer::default()));
        answer.borrow_mut().rules.id = id.to_owned();
        let clock = self.clock.clone();
        let task = self.stage.borrow().tasks.spawn("answer", |cancel| async move {
            until(&cancel, clock.sleep(lasts)).await?;
            Ok(())
        });
        answer.borrow_mut().task = Some(task);
        answer
    }

    /// The made-up models: the writer of her songs and the translators.
    fn line(self: &Rc<Self>) -> Models {
        let (tables, clock, url) = {
            let stage = self.stage.borrow();
            (stage.models.clone(), stage.clock.clone(), stage.config.chat_url.clone())
        };
        let mut models = Models::new(tables, clock, &url);
        let world = Rc::clone(self);
        models.line = Rc::new(move |request: ModelStreamReq, stop, mut heard| {
            let world = Rc::clone(&world);
            Box::pin(async move {
                let system = request.messages[0]["content"].as_str().unwrap_or_default();
                let mark: String = Sha256::digest(system.as_bytes()).iter().take(6).map(|byte| format!("{byte:02x}")).collect();
                let user = request.messages[1]["content"].clone();
                if request.max_tokens == 2500 {
                    // the writer: the first of a line-up takes its time, those that stand in do not
                    if world.writing.replace(true) {
                    } else {
                        let after = World::pop(&world.write, 1.0.into());
                        world.clock.sleep(num(&after)).await;
                    }
                    let reply = World::pop(&world.write, json!({"fail": "lost"}));
                    world.note(vec!["complete".into(), request.model.into(), mark.into(), user, request.max_tokens.into()]);
                    return match reply.as_str() {
                        Some(said) => {
                            world.writing.set(false);
                            heard(StreamEvent::Delta(said.to_owned()));
                            Ok(())
                        }
                        None => Err(OutError::Network("lost".into())),
                    };
                }
                world.note(vec!["translate".into(), request.model.clone().into(), mark.into(), user, request.max_tokens.into()]);
                let entry = {
                    let mut translate = world.translate.borrow_mut();
                    let script = translate.get_mut(&request.model).and_then(Value::as_array_mut).filter(|script| !script.is_empty());
                    script.map_or_else(|| json!({"fail": "lost"}), |script| script.remove(0))
                };
                world.clock.sleep(num(&entry["after"])).await;
                for (k, part) in list(&entry["say"]).into_iter().enumerate() {
                    if k > 0 && num(&entry["gap"]) > 0.0 {
                        world.clock.sleep(num(&entry["gap"])).await;
                    }
                    if stop.is_cancelled() {
                        break;
                    }
                    heard(StreamEvent::Delta(text(&part)));
                }
                if stop.is_cancelled() {
                    return Ok(());
                }
                match entry["fail"].as_str() {
                    None => Ok(()),
                    Some("refused") => Err(OutError::ModelRefused { status: 429, body: "busy".into(), retry_after: None }),
                    Some("declined") => Err(OutError::Declined("declined".into())),
                    Some("garbled") => Err(OutError::Decode("garbled".into())),
                    Some(_) => Err(OutError::Network("lost".into())),
                }
            })
        });
        models
    }
}

/// `asyncio.sleep(0)`: behind what is ready now. (Tokio's `yield_now` lets the timers go first.)
async fn turn() {
    let mut given = false;
    poll_fn(|cx| {
        if std::mem::replace(&mut given, true) {
            return Poll::Ready(());
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await;
}

// ------------------------------------------------------------------ the listener, ffmpeg and the singer

struct Listening {
    world: Rc<World>,
    exited: Rc<Cell<bool>>,
    rows: Queue<Row>,
}

impl Proc for Listening {
    fn has_exited(&mut self) -> bool {
        self.exited.get()
    }

    fn write(&self, line: String) {
        let Value::Object(mut question) = serde_json::from_str(&line).expect("a question") else { panic!("no question") };
        let number = question.remove("id").expect("a number");
        self.world.note(vec!["ear".into(), number.clone(), Value::Object(question)]);
        let entry = World::pop(&self.world.ear, json!({}));
        let (world, exited, rows) = (Rc::clone(&self.world), Rc::clone(&self.exited), self.rows.clone());
        self.world.stage.borrow().tasks.spawn("ear answers", |_| async move {
            for part in list(&entry["parts"]) {
                world.clock.sleep(num(&part[0])).await;
                if exited.get() {
                    return Ok(());
                }
                let mut said = fields(json!({"id": number}));
                said.extend(fields(part[1].clone()));
                rows.put(Row::Line(serde_json::to_vec(&said)?), WhenFull::Refuse);
            }
            if let Some(after) = entry.get("die") {
                world.clock.sleep(num(after)).await;
                exited.set(true);
                rows.put(Row::End, WhenFull::Refuse);
            }
            Ok(())
        });
    }
}

struct Writing {
    world: Rc<World>,
    folder: PathBuf,
    finished: bool,
}

impl Writer for Writing {
    fn write<'a>(&'a mut self, pcm: Vec<u8>) -> Pin<Box<dyn Future<Output = Result<(), Stop>> + 'a>> {
        self.world.note(vec!["ffmpeg write".into(), pcm.len().into()]);
        Box::pin(async {
            turn().await;
            Ok(())
        })
    }

    fn finish<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Result<(), Stop>> + 'a>> {
        Box::pin(async {
            for name in ["whole.m4a", "song.wav", "song.m3u8"] {
                sys::replace_file_unsynced(&self.folder.join(name), 0o600, b"sound")?;
            }
            self.finished = true;
            self.world.note(vec!["ffmpeg finished".into()]);
            Ok(())
        })
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        if !self.finished {
            self.world.note(vec!["ffmpeg killed".into()]);
        }
    }
}

struct Around(Rc<World>);

impl songs::Outside for Around {
    fn other_lyrics(&self, _stage: &Rc<RefCell<Stage>>, looked: Looked) -> Later<Result<Others, Stop>> {
        let world = Rc::clone(&self.0);
        Box::pin(async move {
            turn().await;
            let wrong: Vec<Value> = looked.wrong.into_iter().map(Value::from).collect();
            let doubted: Vec<Value> = looked.doubted.into_iter().map(Value::from).collect();
            world.note(vec!["other".into(), looked.track["id"].clone(), wrong.into(), doubted.into()]);
            let entry = World::pop(&world.others, "fail".into());
            if entry == "fail" {
                world.clock.sleep(1.0).await;
                return Err(raised("OSError"));
            }
            world.clock.sleep(num(&entry[0])).await;
            let found = list(&entry[1])
                .into_iter()
                .map(|found| {
                    let lines = list(&found[0])
                        .into_iter()
                        .map(|line| Line { t_ms: line["t_ms"].as_i64().map(i128::from), text: text(&line["text"]) })
                        .collect();
                    let check = &found[1];
                    let by = list(&check["by"]).iter().map(text).collect();
                    let script: &'static str = text(&check["script"]).leak();
                    let check = Check { by, confirmed: check["confirmed"] == true, script, agreement: num(&check["agreement"]) };
                    Lyrics { lines, check }
                })
                .collect();
            let silent = list(&entry[2]).iter().map(|name| -> &'static str { text(name).leak() }).collect();
            Ok((found, silent))
        })
    }

    fn models(&self, _stage: &Rc<RefCell<Stage>>) -> Models {
        self.0.writing.set(false);
        self.0.line()
    }

    fn singer(&self, url: String, body: Option<Value>) -> Later<Result<Answered, Stop>> {
        let world = Rc::clone(&self.0);
        Box::pin(async move {
            let path = url.strip_prefix("http://127.0.0.1:23765/api/sessions").expect("the singer").to_owned();
            world.note(vec!["singer".into(), path.clone().into(), body.unwrap_or(Value::Null)]);
            world.clock.sleep(0.05).await;
            if path.is_empty() {
                let refused = world.singer.borrow().front().is_some_and(|first| first.get("fail").is_some());
                return if refused { Err(raised("OSError")) } else { Ok(Answered::Json(json!({"id": "s1"}))) };
            }
            if path.contains("/events") {
                let row = World::pop(&world.singer, json!({"events": []}));
                world.clock.sleep(num(&row["after"])).await;
                return Ok(Answered::Json(json!({"events": row["events"]})));
            }
            if path.contains("/pcm") {
                return Ok(Answered::Bytes(vec![0; 64]));
            }
            Ok(Answered::Json(json!({})))
        })
    }

    fn tape(&self, command: CommandSpec) -> Result<Box<dyn Writer>, Stop> {
        let argv: Vec<Value> = command.argv.iter().map(|word| word.to_string_lossy().into_owned().into()).collect();
        let folder = command.argv.last().map(Path::new).and_then(Path::parent).expect("a folder").to_path_buf();
        self.0.note(vec!["ffmpeg".into(), argv.into()]);
        Ok(Box::new(Writing { world: Rc::clone(&self.0), folder, finished: false }))
    }

    fn listener(&self) -> Start {
        let world = Rc::clone(&self.0);
        Box::new(move |command: &CommandSpec, _tasks: &TaskSet| {
            let argv: Vec<Value> = command.argv.iter().map(|word| word.to_string_lossy().into_owned().into()).collect();
            let EnvSpec::Overlay { set, .. } = &command.env else { panic!("the listener's own environment") };
            let env = |name: &str| Value::from(set[std::ffi::OsStr::new(name)].to_string_lossy().into_owned());
            world.note(vec!["start ear".into(), argv.into(), env("CUDA_VISIBLE_DEVICES"), env("TORCH_HOME")]);
            if world.ear.borrow().front().is_some_and(|entry| entry.get("nostart").is_some()) {
                world.ear.borrow_mut().pop_front();
                return Err(raised("FileNotFoundError"));
            }
            let rows = Queue::unbounded();
            let listening = Listening { world: Rc::clone(&world), exited: Rc::default(), rows: rows.clone() };
            Ok(Started { process: Box::new(listening), rows })
        })
    }
}

// ------------------------------------------------------------------ the slices around a performance

struct Played(Rc<World>);

/// The made-up hand of one play.
struct Glance(Rc<World>, Rc<RefCell<Concept>>);

impl PlayLook for Glance {
    fn genre(&self) -> Result<String, Stop> {
        Ok(self.0.given["look"]["genre"].as_str().unwrap_or("other").to_owned())
    }

    fn sheet(&self) -> Result<BTreeMap<String, String>, Stop> {
        Ok(self.1.borrow().sheet.clone())
    }

    fn restyle(&self, looks: Vec<String>) -> Result<bool, Stop> {
        self.0.note(vec!["restyle".into(), looks.into()]);
        Ok(false)
    }
}

/// A generator that is played: a task that says one part after the other, until nobody listens.
fn parts<T: 'static>(world: &World, cancel: &Cancel, body: impl FnOnce(mpsc::Sender<Result<T, Stop>>) -> Later<()>) -> Parts<T> {
    let (tell, told) = mpsc::channel(1);
    let work = body(tell.clone());
    let cancel = cancel.clone();
    world.stage.borrow().tasks.spawn("parts", |_| async move {
        tokio::select! {
            () = cancel.cancelled() => {}
            () = tell.closed() => {}
            () = work => {}
        }
        Ok(())
    });
    told
}

impl Hands for Played {
    fn look(&self, stage: &Rc<RefCell<Stage>>, track: Rc<RefCell<Object>>, model: String, looks: Vec<String>) -> Play {
        let world = &self.0;
        if world.given["joined"] == true {
            return super::Real.look(stage, track, model, looks);
        }
        let given = world.given.get("look").cloned().unwrap_or_else(|| json!({}));
        world.note(vec!["look".into(), track.borrow()["id"].clone(), model.into(), looks.into()]);
        let concept = Rc::new(RefCell::new(Concept {
            sheet: BTreeMap::new(),
            sleeve: Map::new(),
            found: None,
            covered: Cancel::new(),
            known: Cancel::new(),
            seen: Cancel::new(),
            task: None,
        }));
        let (held, clock) = (Rc::clone(&concept), world.clock.clone());
        let task = world.stage.borrow().tasks.spawn("look", |cancel| async move {
            let began = clock.mono();
            // none of these at the instant of another: whose turn it then is is not a matter of the product
            let mut names = ["seen", "known", "covered"];
            let at = |name: &str| {
                given.get(name).map_or(
                    if name == "seen" {
                        0.41
                    } else if name == "known" {
                        0.43
                    } else {
                        0.47
                    },
                    num,
                )
            };
            names.sort_by(|a, b| at(a).total_cmp(&at(b)));
            for name in names {
                until(&cancel, clock.sleep((began + at(name) - clock.mono()).max(0.0))).await?;
                let mut concept = held.borrow_mut();
                match name {
                    "seen" => {
                        concept.sheet = given
                            .get("sheet")
                            .and_then(Value::as_object)
                            .into_iter()
                            .flatten()
                            .map(|(k, v)| (k.clone(), text(v)))
                            .collect();
                        concept.seen.cancel();
                    }
                    "covered" => {
                        concept.sleeve = given.get("sleeve").cloned().map(fields).unwrap_or_default();
                        concept.covered.cancel();
                    }
                    _ => concept.known.cancel(),
                }
            }
            Ok(())
        });
        concept.borrow_mut().task = Some(task);
        (Rc::new(Glance(Rc::clone(&self.0), Rc::clone(&concept))), concept)
    }

    fn course(&self, _stage: &Rc<RefCell<Stage>>, asked: Course, cancel: Cancel) -> Later<Result<Option<Object>, Stop>> {
        let world = Rc::clone(&self.0);
        Box::pin(async move {
            turn().await; // the Python asks in a thread, which begins a turn of the loop later
            let entry = world.given.get("course").cloned().unwrap_or_else(|| json!([0.57, null]));
            world.note(vec!["course".into(), asked.track["id"].clone(), asked.scenes.into(), asked.palette.into(), asked.model.into()]);
            if entry == "fail" {
                until(&cancel, world.clock.sleep(0.5)).await?;
                return Err(Stop::Failed("OSError".into()));
            }
            until(&cancel, world.clock.sleep(num(&entry[0]))).await?;
            Ok(entry[1].as_object().cloned())
        })
    }

    fn dances(&self, _stage: &Rc<RefCell<Stage>>, _track: &Object, _sheet: Option<&BTreeMap<String, String>>) -> Result<Object, Stop> {
        Ok(fields(json!({"styles": ["pop"]})))
    }

    fn made(&self, _stage: &Rc<RefCell<Stage>>, track: &Object, _plan: &Object) -> Result<Object, Stop> {
        Ok(fields(json!({"name": "made", "text": "4 | L 1 2", "hands": ["soft", "soft"], "kind": "made", "of": track["id"]})))
    }

    fn plan(
        &self,
        _stage: &Rc<RefCell<Stage>>,
        track: Object,
        sections: Vec<Value>,
        said: BTreeMap<i64, String>,
        sheet: BTreeMap<String, String>,
        beats: Option<Value>,
        cancel: Cancel,
    ) -> Later<Result<Object, Stop>> {
        let world = Rc::clone(&self.0);
        Box::pin(async move {
            let entry = world.given.get("plan").cloned().unwrap_or_else(|| json!([1.03, {"styles": ["dance"]}]));
            world.note(vec!["plan".into(), track["id"].clone(), sections.into(), json!(said), json!(sheet), beats.unwrap_or(Value::Null)]);
            until(&cancel, world.clock.sleep(num(&entry[0]))).await?;
            Ok(fields(entry[1].clone()))
        })
    }

    fn chain(&self, _stage: &Rc<RefCell<Stage>>, kept: Vec<Plan>, coming: Vec<(Scene, Told, Plan)>) -> Result<Vec<Plan>, Stop> {
        let mut out = kept;
        for (one, said, mut plan) in coming {
            plan.t = plan.t.or(one.t);
            plan.end = plan.end.or(one.end);
            plan.hook = plan.hook.or(one.hook);
            plan.energy = plan.energy.or(one.energy);
            plan.link = Some(Nullable(said.link.ok_or_else(|| raised("KeyError"))?.0));
            plan.way = said.thing;
            plan.thing = Some(Nullable(None));
            plan.entry = Some(Nullable(None));
            plan.told = said.told;
            out.push(plan);
        }
        Ok(out)
    }

    fn choose_moment(
        &self,
        _stage: &Rc<RefCell<Stage>>,
        track: Object,
        lines: Vec<Value>,
        beats: Value,
        sheet: BTreeMap<String, String>,
        cancel: Cancel,
    ) -> Later<Result<Option<Value>, Stop>> {
        let world = Rc::clone(&self.0);
        Box::pin(async move {
            let entry = world.given.get("moment").cloned().unwrap_or_else(|| json!([1.07, null]));
            world.note(vec!["moment?".into(), track["id"].clone(), lines.into(), beats, json!(sheet)]);
            until(&cancel, world.clock.sleep(num(&entry[0]))).await?;
            Ok((!entry[1].is_null()).then(|| entry[1].clone()))
        })
    }

    fn described(&self, _stage: &Rc<RefCell<Stage>>, asked: Described, cancel: &Cancel) -> Parts<Scenes> {
        let world = Rc::clone(&self.0);
        let count = asked.scenes.len();
        world.note(vec![
            "described".into(),
            asked.about.into(),
            asked.scenes.into(),
            json!(asked.text),
            json!(asked.sheet),
            asked.ink.into(),
            asked.palette.into(),
            asked.seen.map_or(Value::Null, Value::Object),
            asked.past.into(),
            asked.wishes.into(),
            asked.model.into(),
            asked.first.into(),
        ]);
        parts(&self.0, cancel, |tell| {
            Box::pin(async move {
                let songs = usize::try_from(world.given["songs"].as_u64().unwrap_or(1)).expect("a count");
                let mut steps = 0_usize;
                loop {
                    let entry = {
                        let mut script = world.described.borrow_mut();
                        if *script == "fail" {
                            None
                        } else {
                            match script.as_array_mut().filter(|script| !script.is_empty()) {
                                Some(script) => Some(script.remove(0)),
                                None => return,
                            }
                        }
                    };
                    let Some(entry) = entry else {
                        world.clock.sleep(1.0).await;
                        drop(tell.send(Err(Stop::Failed("ValueError".into()))).await);
                        return;
                    };
                    world.clock.sleep(num(&entry[0])).await;
                    let made: BTreeMap<i64, Object> =
                        fields(entry[2].clone()).into_iter().map(|(k, v)| (k.parse().expect("a number"), fields(v))).collect();
                    let (none, all) = (made.is_empty(), made.len() >= count);
                    if tell.send(Ok((fields(entry[1].clone()), made))).await.is_err() {
                        return;
                    }
                    steps = steps.saturating_add(1);
                    if steps == songs.saturating_mul(3) || none || all {
                        return;
                    }
                    // as a generator, it goes on when it is asked for more
                    drop(tell.reserve().await);
                }
            })
        })
    }

    fn taste_of(
        &self,
        _stage: &Rc<RefCell<Stage>>,
        track: Box<dyn Fn() -> Object>,
        beats: Pin<Box<dyn Future<Output = Object>>>,
        singing: Option<Task>,
        cancel: &Cancel,
    ) -> Parts<Object> {
        let world = Rc::clone(&self.0);
        parts(&self.0, cancel, |tell| {
            Box::pin(async move {
                // told at an instant of its own: in which turn it is asked is not a matter of the product
                world.clock.sleep(0.013).await;
                world.note(vec!["taste".into(), track()["id"].clone(), singing.is_some().into()]);
                let entries =
                    world.given.get("taste").map_or_else(|| list(&json!([[0.53, {"genre": [["pop", 0.6]], "dance": 0.6}]])), list);
                let mut beats = Some(beats);
                for mut entry in entries {
                    if entry[0] == "beats" {
                        if let Some(singing) = &singing {
                            singing.done().await;
                        }
                        let measured = beats.take().expect("once").await;
                        let lyrics = track().get("lyrics").and_then(Value::as_array).map_or(0, Vec::len);
                        world.note(vec!["taste beats".into(), track()["id"].clone(), measured["duration"].clone(), lyrics.into()]);
                        entry = json!([entry[1], entry[2]]);
                    }
                    world.clock.sleep(num(&entry[0])).await;
                    if tell.send(Ok(fields(entry[1].clone()))).await.is_err() {
                        return;
                    }
                    drop(tell.reserve().await);
                }
            })
        })
    }

    fn dance_of(
        &self,
        _stage: &Rc<RefCell<Stage>>,
        track: Object,
        heard: dance::Heard,
        playing: Box<dyn Fn() -> bool>,
        cancel: &Cancel,
    ) -> mpsc::Receiver<Result<Object, NoDance>> {
        let world = Rc::clone(&self.0);
        let (tell, told) = mpsc::channel(1);
        let cancel = cancel.clone();
        self.0.stage.borrow().tasks.spawn("point", |_| async move {
            let work = async {
                world.clock.sleep(0.017).await;
                world.note(vec!["point".into(), track["id"].clone()]);
                let song = match heard.await {
                    Ok(song) => song,
                    Err(why) => {
                        drop(tell.send(Err(why)).await);
                        return;
                    }
                };
                // in how many turns the recording is ready is Python's own affair
                world.clock.sleep(0.003).await;
                world.note(vec![
                    "point song".into(),
                    track["id"].clone(),
                    song.audio.to_string_lossy().into_owned().into(),
                    song.beats["duration"].clone(),
                    song.lines.len().into(),
                    playing().into(),
                ]);
                for entry in list(&world.given["point"]) {
                    world.clock.sleep(num(&entry[0])).await;
                    if tell.send(Ok(fields(entry[1].clone()))).await.is_err() {
                        return;
                    }
                }
            };
            tokio::select! {
                () = cancel.cancelled() => {}
                () = tell.closed() => {}
                () = work => {}
            }
            Ok(())
        });
        told
    }

    fn is_danced(&self, _stage: &Rc<RefCell<Stage>>, track: &Object, sheet: &BTreeMap<String, String>) -> Result<bool, Stop> {
        if self.0.given["asked_dance"] == true {
            return Ok(true);
        }
        let taste = match track.get("taste").filter(|taste| value::truthy(taste)) {
            None => None,
            Some(taste) => Some(taste.as_object().ok_or_else(|| raised("AttributeError"))?),
        };
        let dance = match taste.and_then(|taste| taste.get("dance")) {
            Some(dance) => Some(value::number(dance).ok_or_else(|| raised("TypeError"))?),
            None => None,
        };
        let genre = taste
            .and_then(|taste| taste.get("genre"))
            .and_then(|genre| genre.get(0))
            .and_then(|first| first.get(0))
            .and_then(Value::as_str)
            .map(|kind| vec![(kind.to_owned(), 0.0)]);
        let said = sheet.get("GENRE").map_or("", String::as_str);
        Ok(point_dance::is_danced(&point_dance::Taste { dance, genre }, said, false))
    }

    fn recording(&self, _stage: &Rc<RefCell<Stage>>, track_id: String) -> Later<Result<PathBuf, Stop>> {
        let world = Rc::clone(&self.0);
        Box::pin(async move {
            world.clock.sleep(0.51).await;
            // told when it is there: in how many turns it is asked for is Python's own affair
            world.note(vec!["recording".into(), track_id.clone().into()]);
            Ok(PathBuf::from(format!("/music/{track_id}.m4a")))
        })
    }

    fn playable(&self, _stage: &Rc<RefCell<Stage>>, _track: Object) -> Later<Result<Option<Value>, Stop>> {
        let package = self.0.given.get("playable").cloned();
        Box::pin(async move {
            // the Python's thread answers after one turn of the loop
            turn().await;
            Ok(package)
        })
    }

    fn letters(&self, _stage: &Rc<RefCell<Stage>>, cue: String) -> Later<Result<(String, Option<Value>), Stop>> {
        let shaped = cue.starts_with("<cue ") && cue.contains("id=\"l0\"");
        Box::pin(async move {
            turn().await;
            Ok(if shaped {
                let shapes = json!({"type": "data", "key": "glyphs l0", "value": {"font": "f"}});
                (cue.replacen("<cue ", "<cue shaped=\"1\" ", 1), Some(shapes))
            } else {
                (cue, None)
            })
        })
    }

    fn translators(&self, _stage: &Rc<RefCell<Stage>>) -> Result<Vec<String>, Stop> {
        Ok(vec!["made-up/a".to_owned(), "made-up/b".to_owned()])
    }

    fn models(&self, _stage: &Rc<RefCell<Stage>>) -> Models {
        self.0.line()
    }

    fn send(
        &self,
        stage: &Rc<RefCell<Stage>>,
        session: &Rc<RefCell<Session>>,
        mut message: Object,
        of: Option<i64>,
        cancel: Cancel,
    ) -> Later<Result<i64, Stop>> {
        if self.0.given["joined"] == true {
            return super::Real.send(stage, session, message, of, cancel);
        }
        let (world, number) = (Rc::clone(&self.0), self.0.number_of(session));
        let device = session.borrow().device.clone();
        Box::pin(async move {
            let pause = num(&world.given["send_s"]);
            if pause > 0.0 {
                until(&cancel, world.clock.sleep(pause)).await?;
            }
            if message["type"] == "moment" {
                number.set(number.get().saturating_add(1));
                message.insert("id".into(), number.get().into());
            }
            if of.is_none_or(|of| of == number.get()) {
                world.note(vec!["send".into(), device.as_ref().into(), Value::Object(message)]);
            }
            Ok(number.get())
        })
    }

    fn tell(&self, _stage: &Rc<RefCell<Stage>>, message: Object, cancel: Cancel) -> Later<Result<(), Stop>> {
        let world = Rc::clone(&self.0);
        Box::pin(async move {
            let pause = num(&world.given["send_s"]);
            if pause > 0.0 {
                until(&cancel, world.clock.sleep(pause)).await?;
            }
            world.note(vec!["tell".into(), Value::Object(message)]);
            Ok(())
        })
    }

    fn leave(&self, stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) {
        board::leave(stage, session, None);
    }

    fn answer(
        &self,
        _stage: &Rc<RefCell<Stage>>,
        session: &Rc<RefCell<Session>>,
        sid: &str,
        ask: String,
        data: Object,
        model: String,
        situation: &str,
    ) -> Result<(), Stop> {
        self.0.note(vec!["answer".into(), sid.into(), ask.into(), Value::Object(data), model.into(), situation.into()]);
        let answer = self.0.fake_answer(sid, self.0.given["answer_s"].as_f64().unwrap_or(1.0));
        session.borrow_mut().answers = vec![answer];
        Ok(())
    }
}

// ------------------------------------------------------------------ playing a scene

fn known(world: &World) -> Value {
    let stage = world.stage.borrow();
    stage
        .performances
        .known
        .iter()
        .map(|(id, p): &(Value, Shared)| {
            let p = p.borrow();
            let device = p.session.as_ref().map_or(Value::Null, |session| session.borrow().device.as_ref().into());
            json!([id, device, p.model, p.task.as_ref().is_some_and(Task::is_done)])
        })
        .collect()
}

fn past(world: &World) -> Value {
    assert!(world.stage.borrow().performances.past.len() <= PAST);
    world.stage.borrow().performances.past.iter().cloned().collect()
}

fn library(world: &World) -> Library {
    Library::new(&world.room.join("cue-library.sqlite3"))
}

fn files(world: &World) -> Value {
    let mut out = Map::new();
    if let Ok(wishes) = fs::read_to_string(world.room.join("cue/wishes.json")) {
        out.insert("wishes".into(), serde_json::from_str(&wishes).expect("the wishes"));
    }
    let mut folders: Vec<PathBuf> =
        fs::read_dir(world.room.join("songs")).map(|all| all.filter_map(|one| Some(one.ok()?.path())).collect()).unwrap_or_default();
    folders.sort();
    for folder in folders {
        let mut inside: Vec<String> =
            fs::read_dir(&folder).expect("a folder").filter_map(|one| one.ok()?.file_name().into_string().ok()).collect();
        inside.sort();
        let sheet =
            fs::read_to_string(folder.join("lyrics.json")).ok().map(|sheet| serde_json::from_str::<Value>(&sheet).expect("a sheet"));
        out.insert(format!("song {}", out.len()), json!([inside, sheet.unwrap_or(Value::Null)]));
    }
    Value::Object(out)
}

struct Running {
    world: Rc<World>,
    tasks: TaskSet,
    named: Vec<(String, Task)>,
}

impl Running {
    fn keep(&mut self, name: String, task: Task) {
        self.named.retain(|(had, _)| *had != name);
        self.named.push((name, task));
    }

    /// `Session.perform`.
    fn perform(&mut self, session: &Rc<RefCell<Session>>, mut track: Object, model: String) {
        let stage = Rc::clone(&self.world.stage);
        let id = track["id"].clone();
        let anew = track.remove("anew").is_some();
        if !anew && performs(&stage, session, id.as_str().expect("a name")) {
            self.world.note(vec!["goes on".into(), id]);
            return;
        }
        if let Some(making) = &session.borrow().making {
            making.cancel();
        }
        board::leave(&stage, session, None);
        let id = text(&id);
        session.borrow_mut().away.retain(|song, _| *song == id);
        let screen = Rc::clone(session);
        let task = ran(&self.tasks, &self.world, format!("perform {id}"), |cancel| async move {
            perform(&stage, &screen, track, model, &cancel).await
        });
        session.borrow_mut().play = Some(task);
    }

    /// `Session._sing`.
    fn sing(&mut self, session: &Rc<RefCell<Session>>, wish: String, model: String) {
        if let Some(making) = &session.borrow().making {
            making.cancel();
        }
        let (stage, screen, world) = (Rc::clone(&self.world.stage), Rc::clone(session), Rc::clone(&self.world));
        let task = ran(&self.tasks, &self.world, "sing".to_owned(), |cancel| async move {
            let sung = sing(&stage, &screen, wish, model, &cancel).await;
            if let Err(Stop::Failed(_)) = &sung {
                let device = screen.borrow().device.clone();
                let message = fields(json!({"type": "song", "device": device.as_ref(), "track": null}));
                Played(world).tell(&stage, message, cancel).await?;
            }
            sung
        });
        session.borrow_mut().making = Some(task);
    }
}

/// What the director's task would log. The work hears its cancel itself: what it does before it ends is done.
fn ran<F>(tasks: &TaskSet, world: &Rc<World>, name: String, work: impl FnOnce(Cancel) -> F) -> Task
where
    F: Future<Output = Result<(), Stop>> + 'static,
{
    let world = Rc::clone(world);
    tasks.spawn("step", |cancel| {
        let work = work(cancel);
        async move {
            let how = match work.await {
                Ok(()) => "done",
                Err(Stop::Cancelled) => "cancelled",
                Err(Stop::Failed(_)) => "raised",
            };
            world.note(vec![how.into(), name.into()]);
            Ok(())
        }
    })
}

fn expand(of: &Value, table: &[Value]) -> Value {
    match of {
        Value::Object(fields) => match (fields.len(), fields.get("$").and_then(Value::as_u64)) {
            (1, Some(at)) => expand(&table[usize::try_from(at).expect("a place")], table),
            _ => Value::Object(fields.iter().map(|(name, v)| (name.clone(), expand(v, table))).collect()),
        },
        Value::Array(list) => list.iter().map(|v| expand(v, table)).collect(),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => other.clone(),
    }
}

fn stage(room: &Path, clock: Clock) -> Rc<RefCell<Stage>> {
    let mut config = Config::at(room).expect("a configuration");
    config.data = room.join("cue");
    config.materials = config.data.join("materials");
    config.recordings = room.join("no-recordings");
    config.default_model = "made-up/song".to_owned();
    config.songs = room.join("songs");
    config.token = room.join("token");
    config.stage_url = "http://stage".to_owned();
    fs::create_dir_all(&config.data).expect("a folder");
    sys::replace_file_unsynced(&config.token, 0o600, b"key\n").expect("a token");
    Rc::new(RefCell::new(Stage::new(Arc::new(config), clock)))
}

async fn connect(world: &Rc<World>, tasks: &TaskSet, channel: &'static str) -> Rc<crate::course_line::Input> {
    let heard = Rc::clone(world);
    let message = Box::new(move |line: String| {
        heard.note(vec![channel.into(), serde_json::from_str(&line).expect("a message")]);
    });
    let ended = Rc::clone(world);
    let end = move |ok: bool| ended.note(vec![channel.into(), if ok { "ended" } else { "failed" }.into()]);
    crate::links::course::connect(&world.stage, tasks, channel, Rc::default(), message, end).await.0
}

async fn play(scene: Value, full: bool) -> Vec<Value> {
    let home = tempfile::tempdir().expect("a folder");
    let room = home.path().join("room");
    fs::create_dir_all(&room).expect("a folder");
    let clock = Clock::by_hand(BASE, WALL);
    let stage = stage(&room, clock.clone());
    let given = scene["world"].clone();
    if let Some(wishes) = given.get("wishes") {
        sys::replace_file_unsynced(&room.join("cue/wishes.json"), 0o600, wishes.to_string().as_bytes()).expect("the wishes");
    }
    let scripts = stage.borrow().config.scripts.to_string_lossy().into_owned();
    let places = vec![(room.to_string_lossy().into_owned(), "$ROOM"), (scripts, "$STAGE")];
    let world = Rc::new(World {
        stage: Rc::clone(&stage),
        clock: clock.clone(),
        trace: Trace { clock: clock.clone(), places, full, on: Cell::new(true), entries: RefCell::default() },
        room,
        ear: RefCell::new(list(&given["ear"])),
        others: RefCell::new(list(&given["others"])),
        described: RefCell::new(given.get("described").cloned().unwrap_or_else(|| json!([]))),
        translate: RefCell::new(given.get("translate").cloned().map(fields).unwrap_or_default()),
        write: RefCell::new(list(&given["write"])),
        singer: RefCell::new(list(&given["singer"])),
        screens: RefCell::default(),
        writing: Cell::new(false),
        given,
    });
    stage.borrow_mut().songs.played(Rc::new(Around(Rc::clone(&world))));
    stage.borrow_mut().performances.played(Rc::new(Played(Rc::clone(&world))));
    let mut running = Running { world: Rc::clone(&world), tasks: TaskSet::new(&Cancel::new(), |_| {}), named: Vec::new() };
    let links = if world.given["joined"] == true {
        {
            let mut stage = stage.borrow_mut();
            stage.start = 0;
            stage.streams.system.set("SYSTEM".into()).expect("a fresh screen");
            stage.streams.fonts.set(Rc::default()).expect("a fresh screen");
        }
        world.screen("fold");
        Some((connect(&world, &running.tasks, "page").await, connect(&world, &running.tasks, "control").await))
    } else {
        None
    };
    let tracks = scene["tracks"].clone();
    for step in scene["steps"].as_array().expect("steps") {
        // not at the instant of a timer of the product
        let at = BASE + num(&step["at"]) + 0.007 - clock.mono();
        if at > 0.0005 {
            clock.sleep(at).await;
        }
        match (&links, step["do"].as_str()) {
            (Some((_, control)), Some("control")) => control.say(&step["msg"].to_string()),
            (Some((page, _)), Some("clock")) => page.say(&step["msg"].to_string()),
            (Some(_), Some("look")) => {
                let id = &tracks[text(&step["track"])]["id"];
                let p = super::known_as(&stage, id).expect("a playing song");
                let look = Rc::clone(&p.borrow().look);
                world.note(vec!["look".into(), look.genre().expect("a genre").into(), json!(look.sheet().expect("a sheet"))]);
            }
            _ => act(&mut running, &tracks, step),
        }
    }
    let left = BASE + num(&scene["until"]) - clock.mono();
    if left > 0.0005 {
        clock.sleep(left).await;
    }
    world.note(vec!["end".into(), known(&world), past(&world)]);
    world.trace.on.set(false);
    let entries = world.trace.entries.take();
    in_order(entries)
}

/// The lines that are gone are taken off in the order of a set, which is another in every Python: they stand sorted.
fn in_order(mut entries: Vec<Value>) -> Vec<Value> {
    let removal = |entry: &Value| entry[1] == "send" && entry[3]["xml"].as_str().is_some_and(|xml| xml.starts_with("<cue op=\"remove\""));
    let mut at = 0;
    while at < entries.len() {
        let mut end = at;
        while end < entries.len() && removal(&entries[end]) && (0..3).all(|k| entries[end][k] == entries[at][k]) {
            end = end.saturating_add(1);
        }
        entries[at..end].sort_by_key(|entry| entry[3]["xml"].as_str().map(str::to_owned));
        at = end.max(at.saturating_add(1));
    }
    // When a task ended is told after what else happened at that instant: in which turn of the loop it ended is not a
    // matter of the product.
    // a task's end, what it leaves behind, or what another task asks of the listener or a translator beside the sends
    let ends = |entry: &Value| {
        matches!(entry[1].as_str(), Some("done" | "cancelled" | "raised" | "ffmpeg killed" | "translate" | "ear"))
            || entry[1] == "singer" && entry[2].as_str().is_some_and(|path| path.ends_with("/stop"))
    };
    entries.sort_by_cached_key(|entry| {
        let at = (num(&entry[0]) * 1000.0).round().to_bits(); // never below zero
        (at, ends(entry), if ends(entry) { canon(entry) } else { String::new() })
    });
    entries
}

fn act(running: &mut Running, tracks: &Value, step: &Value) {
    let world = Rc::clone(&running.world);
    let stage = Rc::clone(&world.stage);
    let what = text(&step["do"]);
    let session = world.screen(step["on"].as_str().unwrap_or("fold"));
    let model = step["model"].as_str().unwrap_or("made-up/song").to_owned();
    let track = || fields(tracks[step["track"].as_str().expect("which track")].clone());
    let failed = |result: Result<(), Stop>| {
        if result.is_err() {
            world.note(vec!["raised".into(), what.clone().into()]);
        }
    };
    match what.as_str() {
        "prepare" => {
            let track = track();
            let id = text(&track["id"]);
            let hello = session.borrow().rules.hello.clone();
            let shared = Rc::clone(&stage);
            let task = ran(&running.tasks, &world, format!("prepare {id}"), |cancel| async move {
                prepare(&shared, hello, track, model, &cancel).await
            });
            running.keep(format!("prepare {}", step["track"].as_str().unwrap_or_default()), task);
        }
        "perform" => {
            let mut track = track();
            if step["anew"] == true {
                track.insert("anew".into(), true.into());
            }
            running.perform(&session, track, model);
        }
        "sing" => running.sing(&session, text(&step["wish"]), model),
        "clock" => {
            let mut message = fields(step["msg"].clone());
            if message["id"] == "velody-*" {
                let hers = stage
                    .borrow()
                    .performances
                    .known
                    .iter()
                    .find_map(|(id, _)| id.as_str().filter(|id| id.starts_with("velody-")).map(str::to_owned));
                message.insert("id".into(), hers.unwrap_or_else(|| "velody-".to_owned()).into());
            }
            failed(clock(&stage, &session, &message));
        }
        "wish" => match wish(&stage, &session, &fields(step["wish"].clone())) {
            Ok(cannot) => world.note(vec!["cannot".into(), cannot.into()]),
            Err(_) => world.note(vec!["raised".into(), "wish".into()]),
        },
        "lyrics" => {
            let track = track();
            let shared = Rc::clone(&stage);
            running.tasks.spawn("lyrics", |_| async move {
                late_lyrics(&shared, &track);
                Ok(())
            });
        }
        "clear" => {
            {
                let screen = session.borrow();
                if let Some(making) = &screen.making
                    && !screen.play.as_ref().is_some_and(|play| play.is(making))
                {
                    making.cancel();
                }
            }
            if step["anew"] == true {
                failed(start_anew(&stage, &session));
            }
            if step["song"] != true {
                forget_prepared(&stage, &session);
                board::leave(&stage, &session, None);
            }
        }
        "leave" => board::leave(&stage, &session, None),
        "question" => {
            board::settle(&session, None);
            let answer = world.fake_answer("q1", num(&step["lasts"]));
            session.borrow_mut().answers = vec![answer];
        }
        "stop" => {
            let which = step["what"].as_str().unwrap_or("play");
            let task = match which {
                "play" => session.borrow().play.clone(),
                "making" => session.borrow().making.clone(),
                _ => running.named.iter().find(|(name, _)| name == which).map(|(_, task)| task.clone()),
            };
            if let Some(task) = task {
                task.cancel();
            }
        }
        "hear" => {
            let name = step["track"].as_str().expect("which track").to_owned();
            let (track, shared, told) = (track(), Rc::clone(&stage), Rc::clone(&world));
            let part = name.clone();
            let task = ran(&running.tasks, &world, format!("hear {name}"), |cancel| async move {
                let mut parts = songs::hear(&shared, track);
                while let Some(heard) = until(&cancel, parts.next()).await?? {
                    told.note(vec!["part".into(), part.clone().into(), Value::Object(heard)]);
                }
                Ok(())
            });
            running.keep(format!("hear {name}"), task);
        }
        "sing_only" => {
            let words = text(&step["words"]);
            let (shared, told) = (Rc::clone(&stage), Rc::clone(&world));
            let task = ran(&running.tasks, &world, "sing_only".to_owned(), |cancel| async move {
                let song = fields(json!({"title": "곡", "style": "pop", "lyrics": words}));
                let track = Rc::new(RefCell::new(songs::new_track(&shared, &song)?));
                let mut parts = songs::sing(&shared, song, Rc::clone(&track));
                while let Some(heard) = until(&cancel, parts.next()).await?? {
                    told.note(vec!["part".into(), "sung".into(), Value::Object(heard)]);
                }
                drop(parts);
                told.note(vec!["track".into(), Value::Object(track.borrow().clone())]);
                Ok(())
            });
            running.keep("sing_only".to_owned(), task);
        }
        "wake" => {
            let shared = Rc::clone(&stage);
            ran(&running.tasks, &world, "wake".to_owned(), |cancel| async move { songs::wake(&shared, &cancel).await });
        }
        "new_track" => {
            let song = fields(json!({"title": "곡", "style": "pop", "lyrics": step["words"]}));
            match songs::new_track(&stage, &song) {
                Ok(track) => world.note(vec!["new track".into(), Value::Object(track)]),
                Err(_) => world.note(vec!["raised".into(), "new_track".into()]),
            }
        }
        "remember" => {
            let track = Track::of(&Value::Object(track())).expect("a track");
            let found: Vec<Value> = list(&step["words"])
                .iter()
                .enumerate()
                .map(|(n, line)| {
                    let at = num(&line["t_ms"]) / 1000.0;
                    let words = text(&line["text"]);
                    let letters = words.replace(' ', "").chars().count();
                    let chars: Vec<f64> = (0..letters).map(|i| at + 0.1 * i as f64).collect();
                    json!({"n": n, "t": at, "end": at + 2.0, "text": words, "chars": chars})
                })
                .collect();
            let kept =
                library(&world).remember(&track, &found.into(), true, &text(&step["source"]), world.clock.wall()).expect("the library");
            world.note(vec!["remembered".into(), kept.into()]);
        }
        "offered" => {
            let track = Track::of(&Value::Object(track())).expect("a track");
            let offer = library(&world).offered(&track).expect("the library");
            world.note(vec!["offered".into(), serde_json::to_value(offer).expect("an offer")]);
        }
        "files" => world.note(vec!["files".into(), files(&world)]),
        "known" => {
            let away: Map<String, Value> =
                world.screens.borrow().iter().map(|(device, session, _)| (device.clone(), json!(session.borrow().away))).collect();
            world.note(vec!["known".into(), known(&world), past(&world), away.into()]);
        }
        other => panic!("an unknown step: {other}"),
    }
}

fn scripts(name: &str) -> Vec<Value> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts");
    serde_json::from_str(&fs::read_to_string(folder.join(name)).expect("the judge's file")).expect("the judge's JSON")
}

fn run(scene: Value, full: bool) -> Vec<Value> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().start_paused(true).build().expect("a runtime");
    LocalSet::new().block_on(&runtime, play(scene, full))
}

#[test]
fn songs_are_performed_as_the_python_performs_them() {
    let full = sys::env_var("VELODY_JUDGE_FULL").is_ok();
    let mut scenes = scripts(if full { "songs-full.json" } else { "songs.json" });
    let wanted = scripts(if full { "songs-full.trace.json" } else { "songs.trace.json" });
    let shared = scenes.remove(0);
    let table = shared["shared"].as_array().expect("the table");
    assert_eq!(scenes.len(), wanted.len());
    let only = sys::env_var("VELODY_JUDGE_SCENE").ok();
    let mut wrong = Vec::new();
    let mut played = 0_usize;
    for (scene, wanted) in scenes.iter().zip(&wanted) {
        let name = text(&scene["name"]);
        if only.as_ref().is_some_and(|only| !name.contains(only.as_str())) {
            continue;
        }
        assert_eq!(wanted["name"], name);
        played = played.saturating_add(1);
        let got = run(expand(scene, table), full);
        let wanted = wanted["trace"].as_array().expect("a trace");
        let differ = (0..got.len().max(wanted.len())).find(|&at| got.get(at).map(canon) != wanted.get(at).map(canon));
        if let Some(at) = differ {
            let show = |line: Option<&Value>| line.map_or_else(|| "nothing".to_owned(), Value::to_string);
            let cut = |said: String| said.chars().take(if full { 3000 } else { 400 }).collect::<String>();
            if only.is_some() {
                for (side, lines) in [("python", wanted), ("rust  ", &got)] {
                    for (n, line) in lines.iter().enumerate().skip(at.saturating_sub(12)).take(20) {
                        wrong.push(format!("{side} {n}: {}", cut(line.to_string())));
                    }
                }
            }
            wrong.push(format!("{name}, line {at}:\n  python {}\n  rust   {}", cut(show(wanted.get(at))), cut(show(got.get(at)))));
        }
    }
    assert!(played > 0, "no song scenes matched {only:?}");
    sys::report(format_args!("songs: {played} scenes"));
    assert!(wrong.is_empty(), "{} scenes differ:\n{}", wrong.len(), wrong.join("\n"));
}

/// Neither a later measurement nor a new performance can refresh the dict for the taste caller.
#[test]
fn the_true_look_reads_what_the_play_has_learned() {
    let scenes = scripts("songs.json");
    let scene = scenes.iter().find(|one| one["name"] == "joined: the look reads a late taste").expect("the late taste scene");
    let got = run(expand(scene, scenes[0]["shared"].as_array().expect("the table")), false);
    let genres: Vec<_> = got.iter().filter(|row| row[1] == "look").map(|row| row[2].as_str().expect("a genre")).collect();
    assert_eq!(genres, ["other", "pop", "ballad"], "Look should see the first taste, then the whole song");
}
