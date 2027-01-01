//! S2 and S3 against the Python: every scene of `tests/scripts/ask` (or of `VELODY_STAGE_SCRIPTS`) is played on a clock
//! moved by hand on `links.rs` and `ask.rs` with the real streams and hands, with true sockets of pages, watchers and the
//! gateway over played streams, made-up models and painter, and stand-ins for the look-up, foresight, the lessons, the
//! table of cards and the songs. What is asked, sent, called, recorded and left must be what stands in the script's
//! trace (`traces.json.gz`, or NAME.trace.json), which the real `director.py` and `streams.py` wrote.

use crate::answer::Answer;
use crate::ask;
use crate::between::Rooms;
use crate::config::Config;
use crate::course_line::{self, Input, Line};
use crate::course_tests::{Log, differs, made_up, painter, settled};
use crate::http::Call;
use crate::state::{Page, Session, Stage};
use crate::streams;
use flate2::read::GzDecoder;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, Read};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use tokio::task::LocalSet;
use velody_logic::cues;
use velody_logic::foresight::{self as reckoned, Prepared};
use velody_logic::py::num;
use velody_logic::sys;
use velody_serve::{Cancel, Clock, Stop, Task, TaskSet};

const BASE: f64 = 1000.0;
const WALL: f64 = 1_830_000_000.0;
const DEVICE: &str = "fold";

/// What a course hands to the stand-ins and takes from them.
pub(crate) struct Scene {
    clock: Clock,
    log: Log,
    over: Rc<Cell<bool>>,
    script: Value,
    /// What `live` was handed.
    rooms: RefCell<Option<Rc<dyn Rooms>>>,
    /// The answers that are prepared, as `store().ready` holds them.
    ready: RefCell<Vec<Prepared<Rc<RefCell<Answer>>>>>,
}

impl Scene {
    fn now(&self) -> Value {
        json!(((self.clock.mono() - BASE) * 1000.0).round() / 1000.0)
    }

    fn trace(&self, channel: &str, what: impl IntoIterator<Item = Value>) {
        if !self.over.get() {
            let mut entry = vec![self.now(), channel.into()];
            entry.extend(what);
            self.log.borrow_mut().push(Value::Array(entry));
        }
    }

    fn call(&self, what: impl IntoIterator<Item = Value>) {
        self.trace("calls", what);
    }

    fn seconds(&self, of: &str, name: &str, usual: f64) -> f64 {
        self.script[of].get(name).and_then(Value::as_f64).unwrap_or(usual)
    }

    fn number(&self, name: &str) -> f64 {
        self.script[name].as_f64().unwrap_or_default()
    }

    async fn takes(&self, seconds: f64, cancel: &Cancel) -> Result<(), Stop> {
        if seconds > 0.0 {
            velody_serve::until(cancel, self.clock.sleep(seconds)).await?;
        }
        Ok(())
    }
}

thread_local! {
    static SCENE: RefCell<Option<Rc<Scene>>> = const { RefCell::new(None) };
}

fn scene() -> Option<Rc<Scene>> {
    SCENE.with_borrow(Clone::clone)
}

/// What other slices do, as the script says while a course runs on this thread.
pub(crate) mod stand {
    pub(crate) mod foresight {
        use super::super::scene;
        use crate::between::{Answering, Rooms};
        use crate::state::Stage;
        use serde_json::Value;
        use std::cell::RefCell;
        use std::rc::Rc;
        use velody_logic::director::Object;
        use velody_logic::streams::Next;
        use velody_serve::{Cancel, Stop, until};

        pub(crate) async fn answering(stage: &Rc<RefCell<Stage>>, ask: String, hello: Object, cancel: &Cancel) -> Result<Answering, Stop> {
            let Some(scene) = scene() else { return crate::foresight::answering(stage, ask, hello, cancel).await };
            // the real one, with nothing to match, holds the background work off
            let mut held = crate::foresight::answering(stage, String::new(), hello, cancel).await?;
            scene.call(["answering".into(), ask.as_str().into()]);
            if !ask.is_empty() {
                scene.takes(scene.seconds("judge", &ask, 0.0), cancel).await?;
                let mut ready = scene.ready.borrow_mut();
                held.ready = ready.iter().position(|one| one.ask == ask).map(|at| ready.remove(at));
            }
            Ok(held)
        }

        pub(crate) fn answered(stage: &Rc<RefCell<Stage>>, ask: &str, data: &Object, nexts: &[Next]) -> Result<(), Stop> {
            let Some(scene) = scene() else { return crate::foresight::answered(stage, ask, data, nexts) };
            let offered: Vec<&str> = nexts.iter().filter_map(|next| next.ask.as_deref()).filter(|ask| !ask.is_empty()).collect();
            scene.call(["answered".into(), ask.into(), Value::Object(data.clone()), offered.into()]);
            Ok(())
        }

        pub(crate) fn tidy(stage: &Rc<RefCell<Stage>>, location: Option<&Value>) -> Result<(), Stop> {
            let Some(scene) = scene() else { return crate::foresight::tidy(stage, location) };
            scene.call(["tidy".into(), location.cloned().unwrap_or_default()]);
            Ok(())
        }

        pub(crate) fn seen(stage: &Rc<RefCell<Stage>>) -> Result<(), Stop> {
            let Some(scene) = scene() else { return crate::foresight::seen(stage) };
            scene.call(["seen".into()]);
            Ok(())
        }

        pub(crate) fn ready_asks(stage: &Rc<RefCell<Stage>>) -> Result<Vec<String>, Stop> {
            let Some(scene) = scene() else { return crate::foresight::ready_asks(stage) };
            let ready = scene.ready.borrow();
            Ok(ready.iter().filter(|one| *one.stream.borrow().out.done.borrow()).map(|one| one.ask.clone()).collect())
        }

        pub(crate) async fn live(stage: &Rc<RefCell<Stage>>, rooms: Rc<dyn Rooms>, cancel: &Cancel) -> Result<(), Stop> {
            let Some(scene) = scene() else { return crate::foresight::live(stage, rooms, cancel).await };
            *scene.rooms.borrow_mut() = Some(rooms);
            until(cancel, std::future::pending()).await?
        }
    }

    pub(crate) mod look {
        use super::super::scene;
        use crate::between::LookUp;
        use crate::state::Stage;
        use serde_json::Value;
        use std::cell::RefCell;
        use std::rc::Rc;
        use tokio::sync::mpsc;
        use velody_logic::director::Object;
        use velody_serve::{Cancel, Parts, Stop};

        fn asked(scene: &super::super::Scene, what: &str, asked: &LookUp) {
            scene.call([
                what.into(),
                asked.ask.as_str().into(),
                asked.model.as_str().into(),
                asked.have.clone().map_or(Value::Null, Value::Object),
                asked.location.clone().unwrap_or_default(),
                asked.said.as_str().into(),
                asked.guests.into(),
                asked.ahead.into(),
            ]);
        }

        fn found(data: &Value) -> Result<Object, Stop> {
            data.as_object().cloned().ok_or_else(|| Stop::Failed("made to fail".into()))
        }

        pub(crate) async fn look_up(stage: &Rc<RefCell<Stage>>, wanted: LookUp, cancel: &Cancel) -> Result<Object, Stop> {
            let Some(scene) = scene() else { return crate::lookup::look::look_up(stage, wanted, cancel).await };
            asked(&scene, "lookup", &wanted);
            let spec = &scene.script["lookup"][wanted.ask.as_str()];
            scene.takes(spec[0].as_f64().unwrap_or(0.25), cancel).await?;
            if spec.is_null() { Ok(Object::new()) } else { found(&spec[1]) }
        }

        pub(crate) fn look_up_stream(stage: &Rc<RefCell<Stage>>, wanted: LookUp, cancel: &Cancel) -> Parts<Object> {
            let Some(scene) = scene() else { return crate::lookup::look::look_up_stream(stage, wanted, cancel) };
            asked(&scene, "look", &wanted);
            let parts = scene.script["look"][wanted.ask.as_str()].as_array().cloned().unwrap_or_default();
            let (tell, told) = mpsc::channel(parts.len().max(1));
            // the look-up goes on whoever listens
            stage.borrow().tasks.spawn("made-up look-up", |_| async move {
                for part in parts {
                    scene.clock.sleep(part[0].as_f64().unwrap_or(0.25)).await;
                    drop(tell.try_send(found(&part[1])));
                }
                Ok(())
            });
            told
        }
    }

    pub(crate) mod lesson {
        use super::super::scene;
        use crate::state::{Session, Stage};
        use serde_json::Value;
        use std::cell::RefCell;
        use std::rc::Rc;
        use velody_logic::director::Object;
        use velody_serve::{Cancel, Stop, until};

        pub(crate) use crate::lesson::*;

        pub(crate) async fn prepare(
            stage: &Rc<RefCell<Stage>>,
            session: &Rc<RefCell<Session>>,
            lecture: &Rc<RefCell<Lecture>>,
            request: Object,
            ask: String,
            facts: Facts,
            cancel: &Cancel,
        ) -> Result<(), Stop> {
            let Some(scene) = scene() else {
                return crate::lesson::prepare(stage, session, lecture, request, ask, facts, cancel).await;
            };
            let spec = scene.script["lesson"][ask.as_str()].clone();
            let req = lecture.borrow().req.clone();
            scene.call(["lesson".into(), req, ask.into(), Value::Object(request)]);
            if spec["begins"].as_bool().unwrap_or_default() {
                lecture.borrow_mut().begun = true;
                session.borrow_mut().lecture = Some(Rc::clone(lecture));
            }
            scene.takes(spec["takes"].as_f64().unwrap_or(0.25), cancel).await?;
            let found = match until(cancel, facts).await? {
                Ok(found) => Value::Object(found),
                Err(Stop::Cancelled) => return Err(Stop::Cancelled),
                Err(Stop::Failed(_)) => Value::Null,
            };
            scene.call(["looked".into(), found]);
            Ok(())
        }
    }

    pub(crate) mod table {
        use super::super::scene;
        use crate::answer::Answer;
        use crate::state::{Page, Session, Stage};
        use serde_json::Value;
        use std::cell::RefCell;
        use std::rc::Rc;
        use velody_serve::{Cancel, Stop};

        pub(crate) use crate::table::*;

        pub(crate) async fn arrive(
            stage: &Rc<RefCell<Stage>>,
            session: &Rc<RefCell<Session>>,
            page: &Rc<Page>,
            cancel: &Cancel,
        ) -> Result<(), Stop> {
            let Some(scene) = scene() else { return crate::table::arrive(stage, session, page, cancel).await };
            scene.call(["arrive".into()]);
            Ok(())
        }

        pub(crate) async fn away(
            stage: &Rc<RefCell<Stage>>,
            session: &Rc<RefCell<Session>>,
            id: Option<String>,
            kind: &str,
            cancel: &Cancel,
        ) -> Result<(), Stop> {
            let Some(scene) = scene() else { return crate::table::away(stage, session, id, kind, cancel).await };
            scene.call(["away".into(), id.map_or(Value::Null, Value::from), kind.into()]);
            scene.takes(scene.number("away_s"), cancel).await
        }

        pub(crate) async fn put_popup(
            stage: &Rc<RefCell<Stage>>,
            session: &Rc<RefCell<Session>>,
            answer: &Rc<RefCell<Answer>>,
            cancel: &Cancel,
        ) -> Result<(), Stop> {
            let Some(scene) = scene() else { return crate::table::put_popup(stage, session, answer, cancel).await };
            let (req, lead) = {
                let answer = answer.borrow();
                let lead = answer.rules.now.get(&Some("lead".to_owned())).cloned();
                (answer.req.clone(), lead)
            };
            scene.call(["popup".into(), req, lead.map_or(Value::Null, Value::from)]);
            scene.takes(scene.number("popup_s"), cancel).await
        }
    }

    pub(crate) mod performance {
        use super::super::scene;
        use crate::links;
        use crate::state::{Session, Stage};
        use serde_json::Value;
        use std::cell::RefCell;
        use std::rc::Rc;
        use velody_logic::director::Object;
        use velody_serve::{Cancel, Stop};

        pub(crate) use crate::performance::*;

        pub(crate) fn forget_prepared(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) {
            let Some(scene) = scene() else { return crate::performance::forget_prepared(stage, session) };
            scene.call(["forget".into()]);
        }

        pub(crate) fn start_anew(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) -> Result<(), Stop> {
            let Some(scene) = scene() else { return crate::performance::start_anew(stage, session) };
            scene.call(["anew".into()]);
            Ok(())
        }

        pub(crate) fn performs(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, track_id: &str) -> bool {
            let Some(scene) = scene() else { return crate::performance::performs(stage, session, track_id) };
            let on = scene.script["performing"].as_array().is_some_and(|all| all.iter().any(|id| id == track_id));
            scene.call(["performs".into(), track_id.into(), on.into()]);
            on
        }

        pub(crate) async fn perform(
            stage: &Rc<RefCell<Stage>>,
            session: &Rc<RefCell<Session>>,
            track: Object,
            model: String,
            cancel: &Cancel,
        ) -> Result<(), Stop> {
            let Some(scene) = scene() else { return crate::performance::perform(stage, session, track, model, cancel).await };
            let id = track.get("id").cloned().unwrap_or_default();
            scene.call(["perform".into(), Value::Object(track), model.into()]);
            let played = scene.takes(scene.number("perform_s"), cancel).await;
            scene.call([if played.is_ok() { "perform_over" } else { "perform_cancelled" }.into(), id]);
            played
        }

        pub(crate) async fn sing(
            stage: &Rc<RefCell<Stage>>,
            session: &Rc<RefCell<Session>>,
            wish: String,
            model: String,
            cancel: &Cancel,
        ) -> Result<(), Stop> {
            let Some(scene) = scene() else { return crate::performance::sing(stage, session, wish, model, cancel).await };
            let spec = scene.script["sing"][wish.as_str()].clone();
            scene.call(["sing".into(), wish.as_str().into(), model.as_str().into()]);
            let sung = async {
                scene.takes(spec["takes"].as_f64().unwrap_or(0.5), cancel).await?;
                if let Some(data) = spec["overture"].as_object() {
                    links::answer(stage, session, "overture".to_owned(), wish.clone(), data.clone(), model, "record".to_owned())?;
                    scene.takes(spec["after"].as_f64().unwrap_or(0.5), cancel).await?;
                }
                if spec["fail"].as_bool().unwrap_or_default() {
                    return Err(Stop::Failed("made to fail".into()));
                }
                Ok(())
            }
            .await;
            let how = match &sung {
                Ok(()) => "sing_over",
                Err(Stop::Cancelled) => "sing_cancelled",
                Err(Stop::Failed(_)) => "sing_failed",
            };
            scene.call([how.into(), wish.into()]);
            sung
        }
    }
}

fn said<'a>(step: &'a Value, name: &str) -> &'a str {
    step[name].as_str().unwrap_or_default()
}

struct Course {
    scene: Rc<Scene>,
    stage: Rc<RefCell<Stage>>,
    tasks: TaskSet,
    lines: HashMap<String, Rc<Input>>,
    slow: HashMap<String, Rc<Cell<f64>>>,
    cut: BTreeMap<String, Rc<Cell<bool>>>,
}

/// Drive the same sockets from both courses. Without an S2 scene the stand-ins above
/// delegate to the real performance, answers and cards.
pub(crate) async fn connect(
    stage: &Rc<RefCell<Stage>>,
    tasks: &TaskSet,
    kind: &str,
    over: Rc<Cell<bool>>,
    heard: course_line::Said,
    ended: impl FnOnce(bool) + 'static,
) -> (Rc<Input>, Rc<Cell<f64>>, Rc<Cell<bool>>) {
    let clock = stage.borrow().clock.clone();
    let Line { link, input, slow, cut, incoming } = course_line::line(clock, over, heard).await;
    let stage = Rc::clone(stage);
    let kind = kind.to_owned();
    tasks.spawn("line", |parent| async move {
        let result = match kind.as_str() {
            "control" => super::control_link(&stage, &link, incoming, &parent).await,
            "watch" => super::watch_link(&stage, &link, incoming, DEVICE, &parent).await,
            _ => {
                let session = stage.borrow_mut().session(DEVICE);
                let call = Call { target: Arc::from(&b"/ws"[..]), peer: IpAddr::from([127, 0, 0, 1]), headers: Default::default() };
                let page = Page { link, call: Arc::new(call) };
                super::page_link(&stage, &session, page, incoming, kind == "app", &parent).await
            }
        };
        ended(result.is_ok());
        Ok(())
    });
    (input, slow, cut)
}

impl Course {
    async fn open(&mut self, name: &str, kind: &str) {
        let (scene, over, channel) = (Rc::clone(&self.scene), Rc::clone(&self.scene.over), name.to_owned());
        let heard = Box::new(move |text: String| scene.trace(&channel, [text.into()]));
        let (scene, channel) = (Rc::clone(&self.scene), name.to_owned());
        let ended = move |ok: bool| scene.trace(&channel, [if ok { "ended" } else { "failed" }.into()]);
        let (input, slow, cut) = connect(&self.stage, &self.tasks, kind, over, heard, ended).await;
        self.lines.insert(name.to_owned(), input);
        self.slow.insert(name.to_owned(), slow);
        self.cut.insert(name.to_owned(), cut);
    }

    fn session(&self) -> Rc<RefCell<Session>> {
        self.stage.borrow_mut().session(DEVICE)
    }

    async fn step(&mut self, step: &Value) {
        let what = said(step, "do");
        match what {
            "open" => self.open(said(step, "name"), said(step, "kind")).await,
            "say" => self.lines[said(step, "name")].say(&num::json_dumps(&step["msg"], false, false, false)),
            "close" => self.lines[said(step, "name")].close(),
            "slow" => self.slow[said(step, "name")].set(step["s"].as_f64().unwrap_or_default()),
            "cancel" => {
                let task: Option<Task> = {
                    let session = self.session();
                    let screen = session.borrow();
                    let at = step["answer"].as_u64().and_then(|at| usize::try_from(at).ok()).unwrap_or_default();
                    screen.answers.get(at).and_then(|answer| answer.borrow().task.clone())
                };
                if let Some(task) = task {
                    task.cancel();
                }
            }
            "wish" => {
                let what = step["what"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
                self.session().borrow_mut().away = [(said(step, "song").to_owned(), what)].into();
            }
            "screens" | "prepare" | "show" => self.rooms(step).await,
            "state" => {
                let state = self.state();
                self.scene.call(["state".into(), state]);
            }
            "files" => self.files(),
            other => panic!("no step {other}"),
        }
    }

    /// What `live` would do with what it was handed.
    async fn rooms(&mut self, step: &Value) {
        let Some(rooms) = self.scene.rooms.borrow().clone() else { panic!("no rooms yet") };
        let scene = Rc::clone(&self.scene);
        let stage = Rc::clone(&self.stage);
        match said(step, "do") {
            "screens" => {
                let screens: Vec<Value> =
                    rooms.screens().map(|screen| json!([screen.device.as_ref(), screen.hello, screen.nearby])).collect();
                let model = rooms.model().map_or(Value::Null, Value::from);
                scene.call(["screens".into(), screens.into(), rooms.awake().into(), model]);
            }
            "prepare" => {
                let ask = said(step, "ask").to_owned();
                let wish = ask.clone();
                let Some(screen) = rooms.screens().next() else { return };
                let shape = reckoned::shape(&screen.hello).unwrap();
                let wait = step["wait"].as_f64().unwrap_or_default();
                self.tasks.spawn("prepare", move |cancel| async move {
                    scene.takes(wait, &cancel).await?;
                    let produced = rooms.produce(ask.clone(), screen).await;
                    let Ok(produced) = produced else {
                        scene.call(["prepared".into(), ask.into(), "raises".into()]);
                        return Ok(());
                    };
                    scene.call(["prepared".into(), ask.as_str().into(), produced.is_some().into()]);
                    if let Some(answer) = produced {
                        let ready = Prepared {
                            wish: wish.clone(),
                            ask: wish,
                            chance: 0.5,
                            until: WALL + 1e6,
                            shape,
                            r#where: (0.0, 0.0),
                            stream: Rc::clone(&answer),
                        };
                        scene.ready.borrow_mut().push(ready);
                        streams::run(&stage, &answer, &Cancel::new()).await?;
                    }
                    Ok(())
                });
            }
            _ => {
                let Some(screen) = rooms.screens().next() else { return };
                let Some(world) = crate::foresight::world(&self.stage, &screen.hello, said(step, "area")).unwrap() else { return };
                self.tasks.spawn("show", |_| async move { rooms.show(world).await });
            }
        }
    }

    fn state(&self) -> Value {
        let session = self.session();
        let mut screen = session.borrow_mut();
        let rules = screen.rules().clone();
        let task = |task: &Option<Task>| match task {
            None => "none",
            Some(task) if task.is_done() => "done",
            Some(_) => "running",
        };
        let answers: Vec<Value> = screen
            .answers
            .iter()
            .map(|answer| {
                let a = answer.borrow();
                json!([
                    a.req,
                    a.rules.id,
                    *a.out.done.borrow(),
                    a.out.stop.is_cancelled(),
                    a.begun,
                    a.private,
                    a.rules.kid,
                    cues::spot(a.rules.room.0),
                    a.rules.running,
                    a.rules.opened,
                ])
            })
            .collect();
        let mut predicted: Vec<_> = ask::predicted(&screen).iter().collect();
        predicted.sort();
        let cut: Vec<&str> = self.cut.iter().filter(|(_, cut)| cut.get()).map(|(name, _)| name.as_str()).collect();
        json!({
            "data": screen.data,
            "said": screen.said,
            "past": screen.past,
            "n": screen.n,
            "ready": predicted,
            "moment": rules.moment,
            "resting": screen.resting,
            "inherited": screen.inherited,
            "screen": rules.screen.iter().map(|(id, line)| json!([id, line])).collect::<Vec<_>>(),
            "board": rules.board.0.iter().map(|(_, message)| num::json_dumps(&Value::Object(message.clone()), false, false, false)).collect::<Vec<_>>(),
            "speaks_in": screen.speaks_in,
            "answers": answers,
            "lectures": screen.lectures.iter().map(|(id, lecture)| json!([id, lecture.borrow().req])).collect::<Vec<_>>(),
            "lecture": screen.lecture.is_some(),
            "play": task(&screen.play),
            "making": task(&screen.making),
            "held": crate::foresight::held(&self.stage).unwrap(),
            "location": rules.location,
            "away": screen.away,
            "quiet": screen.links.quiet.is_some(),
            "pages": screen.pages.len(),
            "cut": cut,
        })
    }

    fn files(&self) {
        let folder = self.stage.borrow().config.recordings.clone();
        let stamp = Regex::new(r"-\d{4}-\d{6}-").unwrap();
        let mut files: Vec<(String, String)> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap())
            .map(|entry| {
                let name = entry.file_name().into_string().unwrap();
                (stamp.replace(&name, "-<local>-").into_owned(), fs::read_to_string(entry.path()).unwrap())
            })
            .collect();
        files.sort();
        for (file, text) in files {
            let lines: Vec<Value> = text.split('\n').map(Value::from).collect();
            self.scene.call(["file".into(), file.into(), lines.into()]);
        }
    }
}

async fn play(home: PathBuf, script: Value) -> io::Result<Value> {
    let clock = Clock::by_hand(BASE, WALL);
    let (log, asks, paints) = (Log::default(), Log::default(), Log::default());
    let scene = Rc::new(Scene {
        clock: clock.clone(),
        log: Rc::clone(&log),
        over: Rc::default(),
        script: script.clone(),
        rooms: RefCell::default(),
        ready: RefCell::default(),
    });
    SCENE.set(Some(Rc::clone(&scene)));
    let mut config = Config::at(&home)?;
    config.default_model = "m/screen".to_owned();
    config.models_file = home.join("models.json");
    config.recordings = home.join("recordings");
    fs::create_dir_all(&config.recordings)?;
    fs::create_dir_all(&config.data)?;
    sys::replace_file(&config.models_file, 0o600, &serde_json::to_vec(&json!({"fast": script["fast"]}))?)?;
    let worlds: Vec<Value> = script["worlds"].as_array().map_or_else(Vec::new, |worlds| {
        worlds
            .iter()
            .map(|world| json!({"kind": "clear", "about": "a sea", "shape": null, "made": 1.0, "region": world[0], "cues": world[1]}))
            .collect()
    });
    sys::replace_file(&config.data.join("foresight.json"), 0o600, &serde_json::to_vec(&json!({"worlds": worlds}))?)?;
    let mut stage = Stage::new(Arc::new(config), clock.clone());
    stage.start = 5000;
    stage.streams.line = Some(made_up(&script, clock.clone(), Rc::clone(&asks))?);
    stage.streams.paint = Some(painter(clock.clone(), Rc::clone(&paints)));
    let fonts: BTreeMap<String, String> = script["fonts"]
        .as_object()
        .map_or_else(Map::new, Clone::clone)
        .into_iter()
        .filter_map(|(name, kind)| Some((name, kind.as_str()?.to_owned())))
        .collect();
    drop(stage.streams.system.set("SYSTEM".into()));
    drop(stage.streams.fonts.set(Rc::new(fonts)));
    let stage = Rc::new(RefCell::new(stage));
    let mut course = Course {
        scene: Rc::clone(&scene),
        stage: Rc::clone(&stage),
        tasks: TaskSet::new(&Cancel::new(), sys::report),
        lines: HashMap::new(),
        slow: HashMap::new(),
        cut: BTreeMap::new(),
    };
    let shared = Rc::clone(&stage);
    course.tasks.spawn("inner life", |cancel| async move { super::inner_life(&shared, &cancel).await });
    for step in script["steps"].as_array().ok_or_else(|| io::Error::other("no steps"))? {
        let at = BASE + step["at"].as_f64().ok_or_else(|| io::Error::other("a step without its time"))?;
        if at > clock.mono() {
            clock.sleep_until(at).await;
        }
        course.step(step).await;
    }
    clock.sleep_until(BASE + script["until"].as_f64().ok_or_else(|| io::Error::other("no end"))?).await;
    scene.over.set(true);
    // what goes on after the end counts for neither side
    let trace = json!({"log": log.take(), "asks": asks.take(), "paints": paints.take()});
    course.tasks.cancel_and_join().await;
    SCENE.set(None);
    Ok(trace)
}

/// What a socket was sent keeps its order. What was called, on either side of a line, has none within an instant.
fn channels(trace: &mut Value) -> Value {
    let mut lines: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for entry in trace["log"].as_array().into_iter().flatten() {
        let channel = entry[1].as_str().unwrap_or_default().to_owned();
        let mut entry = entry.as_array().cloned().unwrap_or_default();
        entry.remove(1);
        lines.entry(channel).or_default().push(Value::Array(entry));
    }
    if let Some(calls) = lines.get_mut("calls") {
        calls.sort_by_cached_key(|entry| {
            let at = entry[0].as_f64().unwrap_or_default();
            (format!("{at:09.1}"), entry.as_array().map(|parts| Value::from(parts[1..].to_vec()).to_string()))
        });
    }
    settled(trace);
    json!({"lines": lines, "asks": trace["asks"], "paints": trace["paints"]})
}

fn unzipped(file: &Path) -> io::Result<Value> {
    let mut read = Vec::new();
    GzDecoder::new(fs::File::open(file)?).read_to_end(&mut read)?;
    Ok(serde_json::from_slice(&read)?)
}

/// The scenes and what the Python made of each: the kept ones, or those of `folder`, one a file.
fn scenes(folder: &Path, kept: bool) -> io::Result<Vec<(Value, Value, PathBuf)>> {
    if kept {
        let mut read = unzipped(&folder.join("scenes.json.gz"))?;
        let mut traces = unzipped(&folder.join("traces.json.gz"))?;
        let scenes = read["scenes"].as_array_mut().map(std::mem::take).unwrap_or_default();
        return Ok(scenes
            .into_iter()
            .map(|script| {
                let trace = script["name"].as_str().map(|name| traces[name].take()).unwrap_or_default();
                (script, trace, PathBuf::new())
            })
            .collect());
    }
    let mut scripts: Vec<PathBuf> = fs::read_dir(folder)?.map(|entry| entry.map(|entry| entry.path())).collect::<io::Result<_>>()?;
    scripts.retain(|path| path.to_str().is_some_and(|path| path.ends_with(".json") && !path.ends_with(".trace.json")));
    scripts.sort();
    scripts
        .into_iter()
        .map(|path| {
            let script = serde_json::from_slice(&fs::read(&path)?)?;
            let trace = serde_json::from_slice(&fs::read(path.with_extension("trace.json"))?)?;
            Ok((script, trace, path))
        })
        .collect()
}

#[test]
fn late_solid_replaces_photo_only_on_its_own_screen() -> io::Result<()> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/ask");
    let scripts = unzipped(&folder.join("scenes.json.gz"))?;
    let template = scripts["scenes"].as_array().unwrap().iter().find(|s| s["name"] == "look-1").unwrap();
    for cleared in [false, true] {
        let mut script = template.clone();
        let ask = "풍차 구조를 설명해 줘";
        let photo = json!({"kind":"photo", "key":"tower.webp", "of":"풍차", "source":"test"});
        let model = json!({"kind":"solid", "key":"3d-0123456789ab.glb", "of":"풍차", "source":"test"});
        script["look"] = json!({(ask): [
            [0.1, {"shape": true, "pending": [], "notes":"풍차", "materials":[photo]}],
            [18.0, {"shape": true, "notes":"풍차", "materials":[photo, model]}]
        ]});
        let steps = script["steps"].as_array_mut().unwrap();
        steps.truncate(4);
        steps[3]["msg"]["ask"] = ask.into();
        if cleared {
            steps.push(json!({"at":16.0,"do":"say","name":"gw","msg":{"type":"clear","device":"fold"}}));
        }
        let home = tempfile::tempdir()?;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build()?;
        let trace = LocalSet::new().block_on(&runtime, play(home.path().to_owned(), script))?;
        let page: Vec<(f64, Value)> = trace["log"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r[1] == "p1")
            .filter_map(|r| Some((r[0].as_f64()?, serde_json::from_str(r[2].as_str()?).ok()?)))
            .collect();
        let stream = &page.iter().find(|(_, m)| m["type"] == "stream" && m["state"] == "start" && m["id"] != "rest").unwrap().1["id"];
        let shown =
            |m: &Value, key: &str| m["type"] == "cue" && &m["stream"] == stream && m["xml"].as_str().is_some_and(|s| s.contains(key));
        assert!(page.iter().any(|(at, m)| *at < 16.0 && shown(m, "tower.webp")));
        assert!(page.iter().any(|(at, m)| *at < 16.0 && m["type"] == "stream" && &m["id"] == stream && m["state"] == "end"));
        assert!(page.iter().any(|(at, m)| *at > 19.0 && shown(m, "3d-0123456789ab.glb")) != cleared, "late solid lost its answer");
        assert!(!page.iter().any(|(at, m)| *at > 19.0 && m["type"] == "moment"));
    }
    Ok(())
}

#[test]
fn the_requests_take_the_course_of_director_py() -> io::Result<()> {
    let random = sys::env_var("VELODY_STAGE_SCRIPTS").ok();
    let folder = random.as_ref().map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/ask"), PathBuf::from);
    let scenes = scenes(&folder, random.is_none())?;
    assert!(!scenes.is_empty(), "no scenes in {}", folder.display());
    let (count, mut wrong) = (scenes.len(), Vec::new());
    for (script, mut python, path) in scenes {
        let name = script["name"].as_str().unwrap_or_default().to_owned();
        let home = tempfile::tempdir()?;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build()?;
        let mut rust = LocalSet::new().block_on(&runtime, play(home.path().to_owned(), script))?;
        let (python, rust) = (channels(&mut python), channels(&mut rust));
        if let Some(why) = differs(&python, &rust, "") {
            if random.is_some() {
                sys::replace_file(&path.with_extension("rust"), 0o600, &serde_json::to_vec(&rust)?)?;
            }
            wrong.push(format!("{name}: {}", why.chars().take(900).collect::<String>()));
        }
    }
    sys::report(format_args!("ask course: {count} scenes, {} differ", wrong.len()));
    // of random scenes `ties.py` says which differ only by an order of one instant that nobody promises
    assert!(
        random.is_some() || wrong.is_empty(),
        "{} scenes differ\n{}",
        wrong.len(),
        wrong.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
    );
    Ok(())
}
