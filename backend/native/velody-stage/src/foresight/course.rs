//! The scenes of S11, and what both judges of a course over time share. `tests/scripts/foresight.json` holds the scenes and
//! `foresight.trace.json` what `stage/foresight.py` asked, sent and kept in them, on a clock that was moved by hand. They are
//! written by the judge of the plan (`W3/servers/judge/stage_s11_s13`); here the Rust plays the same.

use super::{Drawing, Later, Outside, Unseen, answered, answering, forecast, live, raised, ready_asks, seen, tidy, world};
use crate::answer::{Answer, Stream};
use crate::between::{NewStream, Produced, Rooms, Screen};
use crate::config::Config;
use crate::http::Call;
use crate::models::Models;
use crate::painter::Painting;
use crate::state::{Page, Stage};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use tokio::io::DuplexStream;
use tokio::sync::watch;
use tokio::task::LocalSet;
use velody_logic::director::Object;
use velody_logic::foresight::World;
use velody_logic::streams as logic;
use velody_logic::sys;
use velody_out::net::{ModelStreamReq, OutError, StreamEvent};
use velody_serve::socket::{self, Incoming, Limits};
use velody_serve::{Cancel, Clock, Stop, TaskSet};

pub(crate) const BASE: f64 = 1000.0;
pub(crate) const WALL: f64 = 1_830_000_000.0;

/// The scenes and what the Python did in each.
pub(crate) fn scenes(name: &str) -> (Vec<Value>, Vec<Value>) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts");
    let read = |file: String| -> Vec<Value> {
        serde_json::from_str(&fs::read_to_string(folder.join(file)).expect("the judge's file")).expect("the judge's JSON")
    };
    (read(format!("{name}.json")), read(format!("{name}.trace.json")))
}

/// The key of a lesson that a scene keeps begins with the time where the machine stands, which is not the same everywhere.
/// The scenes are played in 2027; the keys they put there beforehand are of other years.
fn untimed(text: &str) -> String {
    let stamped = text.starts_with("2027")
        && text.len() >= 16
        && text.bytes().take(16).enumerate().all(|(at, b)| if at == 8 || at == 15 { b == b'-' } else { b.is_ascii_digit() });
    if stamped { format!("time-{}", text.get(16..).unwrap_or_default()) } else { text.to_owned() }
}

/// Numbers that are no whole numbers are compared to the thousandth.
fn near(value: &Value) -> Value {
    match value {
        Value::Number(n) if n.is_f64() => json!((n.as_f64().expect("a number") * 1000.0).round() / 1000.0),
        Value::Array(list) => list.iter().map(near).collect(),
        Value::Object(fields) => Value::Object(fields.iter().map(|(name, value)| (untimed(name), near(value))).collect()),
        Value::String(text) => Value::String(untimed(text)),
        Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
    }
}

/// What differs from the Python's trace in this scene, the first line that does.
pub(crate) fn differs(scene: &str, got: &[Value], wanted: &Value) -> Option<String> {
    let wanted = wanted["trace"].as_array().expect("a trace");
    let at = (0..got.len().max(wanted.len())).find(|&at| got.get(at).map(near) != wanted.get(at).map(near))?;
    let show = |line: Option<&Value>| line.map_or_else(|| "nothing".to_owned(), Value::to_string);
    Some(format!("{scene}, line {at}:\n  python {}\n  rust   {}", show(wanted.get(at)), show(got.get(at))))
}

/// What happened, and when.
pub(crate) struct Tape {
    pub clock: Clock,
    entries: RefCell<Vec<Value>>,
}

impl Tape {
    pub(crate) fn new(clock: Clock) -> Rc<Self> {
        Rc::new(Self { clock, entries: RefCell::default() })
    }

    pub(crate) fn note(&self, what: Vec<Value>) {
        let at = ((self.clock.mono() - BASE) * 1000.0).round() / 1000.0;
        let mut line = vec![json!(at)];
        line.extend(what);
        self.entries.borrow_mut().push(Value::Array(line));
    }

    pub(crate) fn take(&self) -> Vec<Value> {
        self.entries.take()
    }

    /// Waits until the scene is so old.
    pub(crate) async fn at(&self, moment: f64) {
        let wait = BASE + moment - self.clock.mono();
        if wait > 0.0005 {
            self.clock.sleep(wait).await;
        }
    }
}

/// A stage of its own in a folder of its own.
pub(crate) fn stage(home: &Path, clock: Clock) -> Rc<RefCell<Stage>> {
    let mut config = Config::at(home).expect("a configuration");
    config.data = home.join("cue");
    config.materials = config.data.join("materials");
    fs::create_dir_all(&config.materials).expect("a folder");
    fs::create_dir_all(&config.share).expect("a folder");
    Rc::new(RefCell::new(Stage::new(Arc::new(config), clock)))
}

/// A page that shows a screen; nothing is ever sent to it. Its other end is held by the caller, so that the line does not
/// fail.
pub(crate) async fn page(clock: Clock) -> (Rc<Page>, (DuplexStream, Incoming)) {
    let (ours, theirs) = tokio::io::duplex(64);
    let (link, incoming) = socket::open(ours, Limits::new(1024), clock, &Cancel::new()).await;
    let call = Call { target: Arc::from(&b""[..]), peer: IpAddr::V4(Ipv4Addr::LOCALHOST), headers: hyper::HeaderMap::new() };
    (Rc::new(Page { link, call: Arc::new(call) }), (theirs, incoming))
}

pub(crate) fn mark(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().take(6).map(|byte| format!("{byte:02x}")).collect()
}

/// The made-up models: each call takes the next entry of the script.
pub(crate) fn models(stage: &Rc<RefCell<Stage>>, tape: &Rc<Tape>, script: &Rc<RefCell<VecDeque<Value>>>) -> Models {
    let (tables, clock, url) = {
        let stage = stage.borrow();
        (stage.models.clone(), stage.clock.clone(), stage.config.chat_url.clone())
    };
    let mut models = Models::new(tables, clock.clone(), &url);
    let (tape, script) = (Rc::clone(tape), Rc::clone(script));
    models.line = Rc::new(move |request: ModelStreamReq, _stop, mut heard| {
        let (tape, script, clock) = (Rc::clone(&tape), Rc::clone(&script), clock.clone());
        // Nothing is asked before it is awaited, as with the real line.
        Box::pin(async move {
            let user = &request.messages[1]["content"];
            tape.note(vec![
                "model".into(),
                request.model.clone().into(),
                mark(request.messages[0]["content"].as_str().unwrap_or_default()).into(),
                user.clone(),
                request.max_tokens.into(),
                request.effort.clone().map_or(Value::Null, Value::String),
            ]);
            let entry = script.borrow_mut().pop_front().unwrap_or_else(|| json!({"fail": "lost"}));
            clock.sleep(entry["after"].as_f64().unwrap_or_default()).await;
            if let Some(fail) = entry["fail"].as_str() {
                return Err(match fail {
                    "refused" => OutError::ModelRefused { status: 429, body: "busy".into(), retry_after: None },
                    "declined" => OutError::Declined("declined".into()),
                    "garbled" => OutError::Decode("garbled".into()),
                    "slow" => OutError::Timeout("slow".into()),
                    "half" => OutError::Incomplete("half".into()),
                    _ => OutError::Network("lost".into()),
                });
            }
            let words = |name: &str| entry[name].as_str().unwrap_or_default().to_owned();
            let said =
                entry["say"].as_str().map_or_else(|| velody_logic::py::num::json_dumps(&entry["say"], false, false, false), str::to_owned);
            let said = format!("{}{said}{}", words("before"), words("then"));
            let half = said.chars().count() >> 1;
            let split = said.char_indices().nth(half).map_or(said.len(), |(at, _)| at);
            let (first, last) = said.split_at(split);
            heard(StreamEvent::Delta(first.to_owned()));
            heard(StreamEvent::Delta(last.to_owned()));
            Ok(())
        })
    });
    models
}

/// Everything foresight asks of others, played.
struct Outer {
    tape: Rc<Tape>,
    scene: Value,
    models: RefCell<Option<Models>>,
    /// What each address answers, one after the other; the last one stays.
    web: RefCell<Map<String, Value>>,
    streams: Rc<RefCell<VecDeque<Value>>>,
    drawings: Rc<RefCell<VecDeque<Value>>>,
    jobs: RefCell<VecDeque<Value>>,
    produced: RefCell<VecDeque<Value>>,
    fast_fails: bool,
    screens: Rc<RefCell<Vec<Value>>>,
    stage: Rc<RefCell<Stage>>,
    tasks: TaskSet,
    made: Cell<usize>,
}

impl Outer {
    fn web_answer(&self, url: &str) -> Value {
        let mut web = self.web.borrow_mut();
        let kind = ["open-meteo", "nominatim", "calendar"].into_iter().find(|kind| url.contains(kind)).expect("an address that is known");
        let Some(Value::Array(answers)) = web.get_mut(kind) else { return json!({"fail": "away"}) };
        if answers.len() > 1 { answers.remove(0) } else { answers.first().cloned().unwrap_or_else(|| json!({"fail": "away"})) }
    }
}

struct Played(Rc<Outer>);

impl Outside for Played {
    fn get(&self, url: String) -> Later<Result<Vec<u8>, Unseen>> {
        let world = Rc::clone(&self.0);
        Box::pin(async move {
            let answer = world.web_answer(&url);
            world.tape.clock.sleep(answer["after"].as_f64().unwrap_or_default()).await;
            world.tape.note(vec!["web".into(), url.clone().into()]);
            match answer["fail"].as_str() {
                Some("cut") => Err(Unseen::Raised(raised("IncompleteRead"))),
                Some(_) => Err(Unseen::Away("URLError")),
                None => Ok(match answer["say"].as_str() {
                    Some(text) => text.as_bytes().to_vec(),
                    None => serde_json::to_vec(&answer["say"]).expect("JSON"),
                }),
            }
        })
    }

    fn history(&self, memory: PathBuf) -> Later<Result<Object, Stop>> {
        super::Real.history(memory)
    }

    fn korean_sky(&self, _stage: &Rc<RefCell<Stage>>, lat: f64, lon: f64) -> Later<Option<String>> {
        self.0.tape.note(vec!["korea".into(), lat.into(), lon.into()]);
        let said = self.0.scene["korea"].as_str().map(str::to_owned);
        Box::pin(std::future::ready(said))
    }

    fn models(&self, _stage: &Rc<RefCell<Stage>>) -> Models {
        self.0.models.borrow().clone().expect("the models")
    }

    fn fast(&self) -> Result<String, Stop> {
        if self.0.fast_fails { Err(raised("KeyError")) } else { Ok("made-up/fast".to_owned()) }
    }

    fn stream(&self, _stage: &Rc<RefCell<Stage>>, new: NewStream) -> Result<Rc<RefCell<Stream>>, Stop> {
        self.0.tape.note(vec![
            "stream".into(),
            new.id.clone().into(),
            new.model.clone().into(),
            new.user.clone().into(),
            new.situation.clone().into(),
            new.system.clone().unwrap_or_default().into(),
            new.limit.into(),
        ]);
        Ok(Rc::new(RefCell::new(Stream {
            id: new.id,
            model: new.model.clone(),
            system: new.system.unwrap_or_default(),
            situation: new.situation,
            limit: new.limit,
            eager: false,
            hurried: false,
            may: Rc::new(|| Ok((true, true))),
            rules: logic::Stream { user: new.user, cues: Vec::new(), started: 0.0, first_cue: None, rank: new.rank },
            nexts: Vec::new(),
            spoken_by: new.model,
            queued: 0.0,
            first_word: None,
            chars: 0,
            out: crate::answer::Output::default(),
        })))
    }

    fn draw(&self, _stage: &Rc<RefCell<Stage>>, drawing: Drawing, cancel: Cancel) -> Later<Result<(), Stop>> {
        let world = Rc::clone(&self.0);
        let (kind, name, queue) = match &drawing {
            Drawing::Stream(stream) => ("stream", stream.borrow().id.clone(), &world.streams),
            Drawing::Answer(answer) => ("answer", answer.borrow().rules.ask.clone(), &world.drawings),
        };
        let entry = queue.borrow_mut().pop_front().unwrap_or_else(|| json!({}));
        let early: Vec<String> = entry["early"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        Box::pin(async move {
            world.tape.note(vec!["draw".into(), kind.into(), name.clone().into()]);
            match &drawing {
                Drawing::Stream(stream) => stream.borrow_mut().rules.cues.extend(early),
                Drawing::Answer(answer) => answer.borrow_mut().rules.stream.cues.extend(early),
            }
            velody_serve::until(&cancel, world.tape.clock.sleep(entry["after"].as_f64().unwrap_or_default())).await?;
            let stopped = drawing.stop().is_cancelled();
            let cues: Vec<String> = entry["cues"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
            let error = entry["error"].as_str().map(str::to_owned);
            let rank = match &drawing {
                Drawing::Stream(stream) => {
                    let mut stream = stream.borrow_mut();
                    if !stopped {
                        stream.rules.cues.extend(cues);
                    }
                    stream.out.error = error;
                    stream.out.done.send_replace(true);
                    stream.rules.rank
                }
                Drawing::Answer(answer) => {
                    let mut answer = answer.borrow_mut();
                    if !stopped {
                        answer.rules.stream.cues.extend(cues);
                    }
                    answer.out.error = error;
                    answer.out.done.send_replace(true);
                    answer.rules.stream.rank
                }
            };
            world.tape.note(vec!["drawn".into(), kind.into(), name.into(), stopped.into(), rank.into()]);
            Ok(())
        })
    }

    fn brief(&self) -> String {
        "brief".to_owned()
    }

    fn compose(&self, _stage: &Rc<RefCell<Stage>>, description: &str, night: bool) -> Result<(String, Vec<String>), Stop> {
        self.0.tape.note(vec!["compose".into(), description.into(), night.into()]);
        let number = self.0.made.get().saturating_add(1);
        self.0.made.set(number);
        let material = self.0.scene["materials"].as_array().and_then(|all| all.get(number.saturating_sub(1))).and_then(Value::as_str);
        let cue = match material {
            Some(material) => format!("<cue id=\"world\" data-material=\"{material}\">{number}</cue>"),
            None => format!("<cue id=\"world\">{number}</cue>"),
        };
        Ok((format!("view {number}"), vec![cue]))
    }

    fn job(&self, stage: &Rc<RefCell<Stage>>, file: &Path) -> Option<Painting> {
        let name = file.file_name()?.to_str()?.to_owned();
        self.0.tape.note(vec!["job".into(), name.clone().into()]);
        let entry = self.0.jobs.borrow_mut().pop_front()?;
        let (make, made) = watch::channel(None);
        let clock = self.0.tape.clock.clone();
        let file = stage.borrow().config.materials.join(name);
        self.0.tasks.spawn("painter", |_| async move {
            clock.sleep(entry["after"].as_f64().unwrap_or_default()).await;
            let fails = entry["fail"].as_bool().unwrap_or_default();
            if entry["file"].as_bool().unwrap_or(!fails) {
                sys::replace_file(&file, 0o600, b"paper").expect("a file");
            }
            make.send_replace(Some(if fails { Err(Arc::from("offline")) } else { Ok(()) }));
            Ok(())
        });
        Some(made)
    }
}

struct Screens(Rc<Outer>);

fn screen_of(entry: &Value) -> Screen {
    Screen {
        device: entry["device"].as_str().expect("a device").into(),
        hello: entry["hello"].as_object().cloned().unwrap_or_default(),
        said: 0,
        nearby: Some(entry["nearby"].clone()).filter(|nearby| !nearby.is_null()),
    }
}

impl Rooms for Screens {
    fn screens(&self) -> Box<dyn Iterator<Item = Screen>> {
        let screens = Rc::clone(&self.0.screens);
        let order: Vec<String> = screens.borrow().iter().map(|entry| entry["device"].as_str().unwrap_or_default().to_owned()).collect();
        Box::new(order.into_iter().filter_map(move |device| {
            screens
                .borrow()
                .iter()
                .find(|entry| entry["device"] == device.as_str() && entry["watched"].as_bool().unwrap_or_default())
                .map(screen_of)
        }))
    }

    fn produce(&self, ask: String, screen: Screen) -> Produced {
        let world = Rc::clone(&self.0);
        let entry = world.produced.borrow_mut().pop_front().unwrap_or(Value::Null);
        Box::pin(async move {
            world.tape.note(vec!["produce".into(), ask.clone().into(), (&*screen.device).into()]);
            world.tape.clock.sleep(entry["after"].as_f64().unwrap_or_default()).await;
            if entry["fail"].as_bool().unwrap_or_default() {
                return Err(raised("OSError"));
            }
            if !entry["data"].is_object() {
                return Ok(None);
            }
            let answer =
                Answer { rules: logic::Answer { ask, data: entry["data"].clone(), ..logic::Answer::default() }, ..Answer::default() };
            Ok(Some(Rc::new(RefCell::new(answer))))
        })
    }

    fn show(&self, shown: World) -> Pin<Box<dyn Future<Output = Result<(), Stop>>>> {
        self.0.tape.note(vec!["show".into(), shown.kind.into(), shown.about.into(), shown.region.into(), shown.cues.into()]);
        Box::pin(async { Ok(()) })
    }

    fn awake(&self) -> bool {
        self.0.screens.borrow().iter().any(|entry| entry["watched"].as_bool().unwrap_or_default())
    }

    fn model(&self) -> Result<String, Stop> {
        Ok("made-up/screen".to_owned())
    }
}

fn queue(of: &Value) -> Rc<RefCell<VecDeque<Value>>> {
    Rc::new(RefCell::new(of.as_array().cloned().unwrap_or_default().into()))
}

fn remember(memory: &Path, said: &Value, known: &Value) {
    let db = velody_store::db::connect(memory).expect("a database");
    db.execute_batch(
        "CREATE TABLE turns (id INTEGER PRIMARY KEY, ts REAL, role TEXT, text TEXT);
         CREATE TABLE facts (id INTEGER PRIMARY KEY, kind TEXT, value TEXT, confidence REAL);",
    )
    .expect("tables");
    for turn in said.as_array().into_iter().flatten() {
        db.execute("INSERT INTO turns (ts, role, text) VALUES (?, ?, ?)", (turn[0].as_f64(), turn[1].as_str(), turn[2].as_str()))
            .expect("a turn");
    }
    for fact in known.as_array().into_iter().flatten() {
        db.execute("INSERT INTO facts (kind, value, confidence) VALUES (?, ?, ?)", (fact[0].as_str(), fact[1].as_str(), fact[2].as_f64()))
            .expect("a fact");
    }
}

fn saved(stage: &Rc<RefCell<Stage>>) -> Value {
    let file = stage.borrow().config.data.join("foresight.json");
    fs::read_to_string(file).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null)
}

async fn play(scene: Value) -> Vec<Value> {
    let home = tempfile::tempdir().expect("a folder");
    let clock = Clock::by_hand(BASE, WALL);
    let tape = Tape::new(clock.clone());
    let stage = stage(home.path(), clock.clone());
    let data = stage.borrow().config.data.clone();
    if let Some(file) = scene.get("file") {
        let text = file.as_str().map_or_else(|| file.to_string(), str::to_owned);
        sys::replace_file(&data.join("foresight.json"), 0o600, text.as_bytes()).expect("a file");
    }
    if let Some(memory) = scene.get("memory") {
        let file = stage.borrow().config.share.join("memory.db");
        remember(&file, &memory["said"], &memory["known"]);
    }
    let screens = Rc::new(RefCell::new(scene["screens"].as_array().cloned().unwrap_or_default()));
    let outer = Rc::new(Outer {
        tape: Rc::clone(&tape),
        models: RefCell::default(),
        web: RefCell::new(scene["web"].as_object().cloned().unwrap_or_default()),
        streams: queue(&scene["streams"]),
        drawings: queue(&scene["drawings"]),
        jobs: RefCell::new(scene["jobs"].as_array().cloned().unwrap_or_default().into()),
        produced: RefCell::new(scene["produced"].as_array().cloned().unwrap_or_default().into()),
        fast_fails: scene["fast_fails"].as_bool().unwrap_or_default(),
        screens,
        stage: Rc::clone(&stage),
        tasks: TaskSet::new(&Cancel::new(), |_| {}),
        made: Cell::default(),
        scene: scene.clone(),
    });
    let script = queue(&scene["model"]);
    *outer.models.borrow_mut() = Some(models(&stage, &tape, &script));
    stage.borrow().foresight.play(Rc::new(Played(Rc::clone(&outer))));

    let tasks = TaskSet::new(&Cancel::new(), |_| {});
    let mut living: Option<velody_serve::Task> = None;
    for step in scene["steps"].as_array().expect("steps") {
        tape.at(step["at"].as_f64().expect("a time")).await;
        match step["do"].as_str().expect("what to do") {
            "live" => {
                let (stage, rooms, tape) = (Rc::clone(&stage), Rc::new(Screens(Rc::clone(&outer))), Rc::clone(&tape));
                living = Some(tasks.spawn("live", |cancel| async move {
                    if live(&stage, rooms, &cancel).await.is_err_and(|why| !matches!(why, Stop::Cancelled)) {
                        tape.note(vec!["raised".into(), "live".into()]);
                    }
                    Ok(())
                }));
            }
            "answering" => {
                let (stage, tape, step) = (Rc::clone(&stage), Rc::clone(&tape), step.clone());
                tasks.spawn("answering", |cancel| async move {
                    let ask = step["ask"].as_str().unwrap_or_default().to_owned();
                    let hello = step["hello"].as_object().cloned().unwrap_or_default();
                    let held = step["hold"].as_f64().unwrap_or_default();
                    match answering(&stage, ask.clone(), hello, &cancel).await {
                        Ok(answering) => {
                            let found = answering
                                .ready
                                .as_ref()
                                .map_or(Value::Null, |ready| json!([ready.wish, ready.ask, ready.stream.borrow().rules.data]));
                            tape.note(vec!["found".into(), ask.clone().into(), found]);
                            velody_serve::until(&cancel, tape.clock.sleep(held)).await?;
                            drop(answering);
                            tape.note(vec!["released".into(), ask.into()]);
                        }
                        Err(Stop::Cancelled) => {}
                        Err(Stop::Failed(_)) => tape.note(vec!["raised".into(), "answering".into()]),
                    }
                    Ok(())
                });
            }
            "answered" => {
                let nexts: Vec<logic::Next> = step["nexts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|next| logic::Next { key: None, ask: next.as_str().map(str::to_owned) })
                    .collect();
                let data = step["data"].as_object().cloned().unwrap_or_default();
                if answered(&stage, step["ask"].as_str().expect("words"), &data, &nexts).is_err() {
                    tape.note(vec!["raised".into(), "answered".into()]);
                }
            }
            "tidy" => {
                if tidy(&stage, Some(&step["location"])).is_err() {
                    tape.note(vec!["raised".into(), "tidy".into()]);
                }
            }
            "seen" => {
                if seen(&stage).is_err() {
                    tape.note(vec!["raised".into(), "seen".into()]);
                }
            }
            "world" => {
                let hello = step["hello"].as_object().cloned().unwrap_or_default();
                let found = match world(&stage, &hello, step["area"].as_str().unwrap_or_default()) {
                    Ok(found) => found.map_or(Value::Null, |world| json!([world.kind, world.about, world.cues])),
                    Err(_) => "raised".into(),
                };
                tape.note(vec!["world".into(), found]);
            }
            "forecast" => {
                let (stage, tape, step) = (Rc::clone(&stage), Rc::clone(&tape), step.clone());
                tasks.spawn("forecast", |cancel| async move {
                    match forecast(&stage, step["location"].clone(), &cancel).await {
                        Ok(weather) => tape.note(vec!["weather".into(), Value::Object(weather)]),
                        Err(Stop::Cancelled) => {}
                        Err(Stop::Failed(_)) => tape.note(vec!["raised".into(), "forecast".into()]),
                    }
                    Ok(())
                });
            }
            "ready" => {
                let ready = ready_asks(&stage).map_or_else(|_| "raised".into(), Value::from);
                tape.note(vec!["ready".into(), ready]);
            }
            "file" => tape.note(vec!["file".into(), saved(&stage)]),
            "jump" => outer.tape.clock.jump(step["by"].as_f64().expect("seconds")),
            "screens" => *outer.screens.borrow_mut() = step["screens"].as_array().cloned().expect("screens"),
            "stop" => {
                if let Some(living) = living.take() {
                    living.cancel();
                    living.done().await;
                }
            }
            "restart" => {
                outer.stage.borrow_mut().foresight = super::Process::default();
                outer.stage.borrow().foresight.play(Rc::new(Played(Rc::clone(&outer))));
            }
            other => panic!("an unknown step: {other}"),
        }
    }
    tape.at(scene["until"].as_f64().expect("an end")).await;
    tasks.cancel_and_join().await;
    tape.note(vec!["end".into(), saved(&stage)]);
    tape.take()
}

#[test]
fn her_quiet_life_runs_as_the_python_does() {
    let (scenes, wanted) = scenes("foresight");
    assert_eq!(scenes.len(), wanted.len());
    let mut wrong = Vec::new();
    for (scene, wanted) in scenes.into_iter().zip(&wanted) {
        let name = scene["name"].as_str().expect("a name").to_owned();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().start_paused(true).build().expect("a runtime");
        let got = LocalSet::new().block_on(&runtime, play(scene));
        wrong.extend(differs(&name, &got, wanted));
    }
    assert!(wrong.is_empty(), "{} scenes differ:\n{}", wrong.len(), wrong.join("\n"));
}

/// What is drawn when Open-Meteo says `code` at `degrees` and the Korean weather service says `korea` of the same place, and whether
/// that service was asked.
fn drawn(code: i64, degrees: f64, korea: Option<&str>) -> (String, bool) {
    let said = json!({"current": {"weather_code": code, "temperature_2m": degrees, "wind_speed_10m": 1}});
    let scene = json!({"web": {"open-meteo": [{"say": said}]}, "korea": korea, "until": 1,
        "steps": [{"at": 0, "do": "forecast", "location": {"lat": 37.57, "lon": 126.98}}]});
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().start_paused(true).build().expect("a runtime");
    let tape = LocalSet::new().block_on(&runtime, play(scene));
    let weather = tape.iter().find(|line| line[1] == "weather").expect("the weather");
    let effect = velody_logic::foresight::effect(weather[2].as_object().expect("an object")).expect("an effect");
    (effect.to_owned(), tape.iter().any(|line| line[1] == "korea"))
}

#[test]
fn it_snows_where_the_korean_service_sees_snow() {
    for code in [53, 61, 80] {
        for korea in ["눈", "눈날림", "비/눈"] {
            assert_eq!(drawn(code, 2.0, Some(korea)), ("snow".to_owned(), true), "no snow where the Korean service sees snow");
        }
    }
    assert_eq!(drawn(53, 2.0, Some("비")), ("rain".to_owned(), true));
    // without that service the sky is as Open-Meteo has it
    assert_eq!(drawn(53, 2.0, None), ("rain".to_owned(), true));
}

#[test]
fn the_korean_service_is_asked_only_about_rain_in_the_cold() {
    for (code, degrees, effect) in [(53, 12.0, "rain"), (0, -3.0, "clear"), (71, -3.0, "snow")] {
        assert_eq!(drawn(code, degrees, Some("눈")), (effect.to_owned(), false), "{code} {degrees}");
    }
}
