//! The table against the Python: the scripts of `tests/scripts/table` (or of `VELODY_STAGE_TABLE_SCRIPTS`) are played on
//! `table.rs` on a clock that is moved by hand, and what it asks, sends and keeps, and when, and what its databases hold at
//! the end, must be what stands in the script's `.trace.json`, which the judge of S12 records from the real `cards.py`.
//! Pages and the gateway's line are true sockets over a stream that is played. The models, the pictures and the look-up
//! stand in here.

use super::{Popup, arrive, away, navigation, put, put_popup, queue, scene as on_the_way, support, touched};
use crate::answer::Answer;
use crate::config::Config;
use crate::http::Call;
use crate::models::Line;
use crate::state::{Page, Session, Stage};
use regex::Regex;
use serde::Deserialize as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::task::LocalSet;
use velody_logic::py::{num, value};
use velody_logic::streams::Ordered;
use velody_logic::support_store::Kind;
use velody_logic::{memory, sys};
use velody_out::net::{ModelStreamReq, OutError, StreamEvent};
use velody_serve::socket::{self, Incoming, Limits, Sender};
use velody_serve::{Cancel, Clock, Stop, TaskSet};
use velody_store::memory::Memory;
use velody_store::support_store::Store;

const BASE: f64 = 1000.0;
const WALL: f64 = 1_830_000_000.0;

/// What a course hands to the stand-ins and takes from them.
struct Scene {
    clock: Clock,
    /// Each entry as it is written, with the folder of the course taken out.
    entries: RefCell<Vec<String>>,
    over: Cell<bool>,
    /// What answers when something is asked outside.
    world: Value,
    room: String,
    /// How often a model has been asked about a thing.
    counts: RefCell<HashMap<(String, String), usize>>,
}

impl Scene {
    fn trace(&self, what: impl IntoIterator<Item = Value>) {
        if !self.over.get() {
            let mut entry = vec![Value::from(format!("{:.2}", self.clock.mono() - BASE))];
            entry.extend(what);
            let line = num::json_dumps(&Value::Array(entry), false, false, false);
            self.entries.borrow_mut().push(line.replace(&self.room, "<room>"));
        }
    }

    fn plan(&self, kind: &str, key: Option<&str>) -> Value {
        let all = &self.world[kind];
        let plan = key.map_or(all, |key| &all[key]);
        if value::truthy(plan) { plan.clone() } else { json!({"after": 0.1}) }
    }

    async fn takes(&self, plan: &Value) {
        self.clock.sleep(plan.get("after").and_then(Value::as_f64).unwrap_or(0.1)).await;
    }
}

thread_local! {
    static SCENE: RefCell<Option<Rc<Scene>>> = const { RefCell::new(None) };
}

fn scene() -> Rc<Scene> {
    SCENE.with_borrow(Clone::clone).expect("a course is played")
}

/// What one of the outside answers, after the time the script gives it.
async fn played(kind: &str, key: Option<&str>, otherwise: Value, what: Vec<Value>) -> Result<Value, Stop> {
    let scene = scene();
    scene.trace(what);
    let plan = scene.plan(kind, key);
    scene.takes(&plan).await;
    if plan.get("fail").is_some_and(value::truthy) {
        return Err(Stop::Failed("made to fail".into()));
    }
    Ok(plan.get("say").cloned().unwrap_or(otherwise))
}

/// `finder.py`, as far as the cards call it.
pub(super) mod photos {
    use super::{Value, json, num, played, value};
    use crate::state::Stage;
    use std::cell::RefCell;
    use std::pin::Pin;
    use std::rc::Rc;
    use std::time::Duration;
    use velody_logic::director::Object;
    use velody_logic::sys;
    use velody_serve::{Cancel, Stop};

    pub(in crate::table) struct Picture(String);

    pub(in crate::table) type Coming = Pin<Box<dyn Future<Output = Option<Picture>>>>;

    fn list(found: Value) -> Result<Vec<Value>, Stop> {
        Ok(found.as_array().cloned().unwrap_or_default())
    }

    pub(in crate::table) async fn photos(
        _: &Rc<RefCell<Stage>>,
        en: String,
        ko: String,
        n: usize,
        free: bool,
        _: bool,
        _: &Cancel,
    ) -> Result<Vec<Value>, Stop> {
        let what = vec!["photos".into(), en.as_str().into(), ko.into(), n.into(), free.into()];
        list(played("photos", Some(&en), json!([]), what).await?)
    }

    pub(in crate::table) async fn naver(_: &Rc<RefCell<Stage>>, query: String, _: &Cancel) -> Result<Vec<Value>, Stop> {
        list(played("naver", Some(&query), json!([]), vec!["naver".into(), query.as_str().into()]).await?)
    }

    pub(in crate::table) async fn small(_: &Rc<RefCell<Stage>>, url: String, _: &Cancel) -> Option<Picture> {
        let what = vec!["small".into(), url.as_str().into()];
        let there = played("small", Some(&url), Value::Null, what).await.is_ok_and(|said| value::truthy(&said));
        there.then_some(Picture(url))
    }

    /// Those that are here in time, as S18 has it: all are started, and none is broken off.
    pub(in crate::table) async fn arrived(coming: Vec<Coming>, patience_s: f64) -> Vec<Option<Picture>> {
        let running: Vec<_> = coming.into_iter().map(sys::local).collect();
        let end = tokio::time::Instant::now().checked_add(Duration::from_secs_f64(patience_s)).unwrap();
        let mut out = Vec::new();
        for one in running {
            out.push(tokio::time::timeout_at(end, one).await.ok().and_then(Result::ok).flatten());
        }
        out
    }

    pub(in crate::table) fn sheet(pictures: &[Picture], columns: u32, cell: u32) -> Result<Vec<u8>, Stop> {
        let ids: Vec<&str> = pictures.iter().map(|picture| picture.0.as_str()).collect();
        Ok(format!("sheet {} {columns} {cell}", ids.join(" ")).into_bytes())
    }

    pub(in crate::table) async fn ask(
        _: &Rc<RefCell<Stage>>,
        question: String,
        picture: Option<Vec<u8>>,
        patience_s: f64,
        _: &Cancel,
    ) -> Result<Object, Stop> {
        let picture = picture.map(|picture| String::from_utf8_lossy(&picture).into_owned());
        let patience = num::int_value(num::round(patience_s).unwrap_or_default());
        let what = vec!["ask".into(), question.into(), picture.into(), patience];
        let said = played("ask", None, json!({}), what).await?;
        Ok(said.as_object().cloned().unwrap_or_default())
    }

    pub(in crate::table) async fn keep_photo(_: &Rc<RefCell<Stage>>, photo: Object, _: &Cancel) -> Result<Option<String>, Stop> {
        let url = photo.get("url").map(value::str).unwrap_or_default();
        let what = vec!["keep".into(), Value::Object(photo)];
        let said = played("keep", Some(&url), Value::Null, what).await?;
        Ok(said.as_str().map(str::to_owned))
    }
}

/// `lookup.py`, as far as the cards call it.
pub(super) mod look {
    use super::{Value, json, played};
    use crate::between::LookUp;
    use crate::state::Stage;
    use std::cell::RefCell;
    use std::rc::Rc;
    use velody_logic::director::Object;
    use velody_serve::{Cancel, Stop};

    pub(in crate::table) async fn named(
        _: &Rc<RefCell<Stage>>,
        query: String,
        wiki: Value,
        ask: String,
        _: &Cancel,
    ) -> Result<Object, Stop> {
        let what = vec!["named".into(), query.as_str().into(), wiki, ask.into()];
        let said = played("named", Some(&query), json!({}), what).await?;
        Ok(said.as_object().cloned().unwrap_or_default())
    }

    pub(in crate::table) async fn look_up(_: &Rc<RefCell<Stage>>, asked: LookUp, _: &Cancel) -> Result<Object, Stop> {
        let what = vec![
            "look".into(),
            asked.ask.as_str().into(),
            asked.model.into(),
            asked.have.map_or(Value::Null, Value::Object),
            asked.location.unwrap_or_default(),
            asked.said.into(),
            asked.guests.into(),
            asked.facts_only.into(),
            asked.ahead.into(),
        ];
        let said = played("look", Some(&asked.ask), json!({}), what).await?;
        Ok(said.as_object().cloned().unwrap_or_default())
    }
}

/// `models.stream_model` as the script says it goes.
fn made_up(scene: Rc<Scene>) -> Line {
    Rc::new(move |request: ModelStreamReq, _stop: Cancel, mut heard: Box<dyn FnMut(StreamEvent)>| {
        let part =
            |at: usize| request.messages.get(at).and_then(|message| message.get("content")).and_then(Value::as_str).unwrap_or_default();
        let (system, user) = (part(0), part(1));
        let mark: String = Sha256::digest(system.as_bytes()).iter().take(6).map(|byte| format!("{byte:02x}")).collect();
        scene.trace([
            "model".into(),
            request.model.as_str().into(),
            mark.into(),
            user.into(),
            request.max_tokens.into(),
            request.effort.clone().into(),
        ]);
        let about: Value = user.split_once("\n\n").and_then(|(about, _)| serde_json::from_str(about).ok()).unwrap_or_default();
        let thing = value::str(&about["thing"]);
        let all = &scene.world["model"];
        let plans = [format!("{thing}@{}", request.model), thing.clone(), "*".to_owned()]
            .iter()
            .find_map(|key| all[key.as_str()].as_array().filter(|plans| !plans.is_empty()).cloned())
            .unwrap_or_else(|| vec![json!({"after": 0.1, "say": {"form": "none"}})]);
        let n = *scene.counts.borrow_mut().entry((thing, request.model.clone())).and_modify(|n| *n = n.saturating_add(1)).or_insert(0);
        let plan = plans[n.min(plans.len().saturating_sub(1))].clone();
        let clock = scene.clock.clone();
        Box::pin(async move {
            clock.sleep(plan.get("after").and_then(Value::as_f64).unwrap_or(0.1)).await;
            match plan.get("fail").and_then(Value::as_str) {
                Some("refused") => return Err(OutError::ModelRefused { status: 429, body: "no".to_owned(), retry_after: None }),
                Some("lost") => return Err(OutError::CutShort("lost".to_owned())),
                Some("declined") => return Err(OutError::Declined("declined".to_owned())),
                Some(_) => return Err(OutError::Decode("garbled".to_owned())),
                None => {}
            }
            let said = &plan["say"];
            heard(StreamEvent::Delta(said.as_str().map_or_else(|| num::json_dumps(said, false, false, false), str::to_owned)));
            Ok(())
        })
    })
}

/// The other end of a socket: what is written is taken at once, then the line may take its time to drain.
struct FakeLine {
    kind: &'static str,
    name: String,
    scene: Rc<Scene>,
    slow: Rc<Cell<f64>>,
    bytes: Vec<u8>,
    draining: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl FakeLine {
    /// Takes the whole frames off what has been written; a server's frames are not masked.
    fn frames(&mut self) {
        loop {
            let [first, second, ..] = self.bytes[..] else { return };
            let (head, length) = match second & 0x7f {
                126 => (4, self.bytes.get(2..4).map(|b| usize::from(u16::from_be_bytes(b.try_into().unwrap())))),
                127 => (10, self.bytes.get(2..10).map(|b| usize::try_from(u64::from_be_bytes(b.try_into().unwrap())).unwrap())),
                short => (2, Some(usize::from(short))),
            };
            let Some(end) = length.and_then(|length| length.checked_add(head)).filter(|end| *end <= self.bytes.len()) else { return };
            if first & 0x0f == 1 {
                let text = String::from_utf8(self.bytes[head..end].to_vec()).unwrap();
                self.scene.trace([self.kind.into(), self.name.as_str().into(), text.into()]);
            }
            self.bytes.drain(..end);
        }
    }
}

impl AsyncRead for FakeLine {
    fn poll_read(self: Pin<&mut Self>, _: &mut Context<'_>, _: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Poll::Pending
    }
}

impl AsyncWrite for FakeLine {
    fn poll_write(mut self: Pin<&mut Self>, _: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.bytes.extend_from_slice(buf);
        self.frames();
        let slow = self.slow.get();
        if slow > 0.0 {
            self.draining = Some(Box::pin(tokio::time::sleep(Duration::from_secs_f64(slow))));
        }
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if let Some(draining) = &mut self.draining {
            std::task::ready!(draining.as_mut().poll(cx));
            self.draining = None;
        }
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

struct Played {
    page: Rc<Page>,
    app: bool,
    slow: Rc<Cell<f64>>,
    _incoming: Incoming,
}

struct Course {
    scene: Rc<Scene>,
    stage: Rc<RefCell<Stage>>,
    /// The operations of the script.
    tasks: TaskSet,
    pages: HashMap<String, Played>,
    answers: HashMap<String, Rc<RefCell<Answer>>>,
}

fn said<'a>(step: &'a Value, name: &str) -> &'a str {
    step[name].as_str().unwrap_or_default()
}

fn kept<T>(done: velody_store::Result<T>) -> T {
    done.unwrap()
}

/// What the databases hold before the course begins.
fn seed(config: &Config, script: &Value) {
    let records = kept(Store::new(config.support_db.clone()));
    let memory = kept(Memory::new(config.memory_db.clone()));
    for one in script["seed"].as_array().into_iter().flatten() {
        let text = |at: usize| one[at].as_str().unwrap();
        let number = |at: usize| one[at].as_f64().unwrap();
        let whole = |at: usize| one[at].as_i64().unwrap();
        match text(0) {
            "begin" => kept(records.begin(text(1), text(2), number(3))),
            "line" => {
                let kind = [Kind::Said, Kind::Asked, Kind::Song].into_iter().find(|kind| kind.word() == text(4)).unwrap();
                kept(records.line(text(1), number(2), text(3), kind));
            }
            "card" => kept(records.card(text(1), &velody_store::support_store::Card::deserialize(&one[2]).unwrap(), 0.0)),
            "end" => {
                kept(records.end(text(1)));
            }
            "summarise" => kept(records.summarise(text(1), text(2), &one[3], whole(4))),
            "day" => {
                let names: Vec<String> = Vec::deserialize(&one[5]).unwrap();
                kept(records.keep_day(text(1), number(2), whole(3), &one[4], &names, number(6)));
            }
            "turn" => {
                let role = if text(1) == "user" { memory::Role::User } else { memory::Role::Assistant };
                kept(memory.record(role, text(2), "s", "voice", number(3)));
            }
            "task" => {
                let files = config.memory_db.parent().and_then(Path::parent).unwrap().join("files");
                let names: Vec<String> = Vec::deserialize(&one[7]).unwrap();
                let paths: Vec<String> = names.iter().map(|name| files.join(name).to_str().unwrap().to_owned()).collect();
                kept(memory.keep_task(text(1), text(2), text(3), number(4), number(5), text(6), &paths));
            }
            "look" => {
                kept(memory.look(text(1), number(2)));
            }
            other => panic!("no seed {other}"),
        }
    }
}

/// Every row of both databases.
fn dump(config: &Config, scene: &Scene) {
    let both: [(&str, &Path, &[&str]); 2] = [
        ("support", &config.support_db, &["modes", "records", "lines", "cards", "days"]),
        ("memory", &config.memory_db, &["turns", "tasks", "task_files", "looked"]),
    ];
    for (name, path, tables) in both {
        let db = velody_store::db::connect(path).unwrap();
        for table in tables {
            let mut statement = db.prepare(&format!("SELECT * FROM {table} ORDER BY rowid")).unwrap();
            let columns = statement.column_count();
            let rows: Vec<Value> = statement
                .query_map([], |row| {
                    (0..columns)
                        .map(|at| {
                            Ok(match row.get_ref(at)? {
                                rusqlite::types::ValueRef::Null => Value::Null,
                                rusqlite::types::ValueRef::Integer(n) => n.into(),
                                rusqlite::types::ValueRef::Real(x) => x.into(),
                                rusqlite::types::ValueRef::Text(t) | rusqlite::types::ValueRef::Blob(t) => {
                                    String::from_utf8_lossy(t).into_owned().into()
                                }
                            })
                        })
                        .collect::<rusqlite::Result<Vec<Value>>>()
                        .map(Value::Array)
                })
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            scene.trace(["db".into(), name.into(), (*table).into(), rows.into()]);
        }
    }
}

fn state(session: &Rc<RefCell<Session>>) -> Value {
    let table = &session.borrow().table;
    let live: Vec<Value> = table.live.iter().map(|card| json!([*card.id, *card.told, card.at - BASE])).collect();
    json!({"state": table.state, "jobs": table.jobs, "way": table.way, "live": live})
}

impl Course {
    fn new(script: &Value, home: &Path) -> Self {
        let clock = Clock::by_hand(BASE, WALL);
        let scene = Rc::new(Scene {
            clock: clock.clone(),
            entries: RefCell::default(),
            over: Cell::new(false),
            world: script["world"].clone(),
            room: home.to_str().unwrap().to_owned(),
            counts: RefCell::default(),
        });
        SCENE.set(Some(Rc::clone(&scene)));
        let mut config = Config::at(home).unwrap();
        config.support_db = home.join("support.db");
        config.memory_db = home.join("memory/memory.db");
        config.data = home.join("data");
        config.models_file = home.join("models.json");
        fs::create_dir(home.join("files")).unwrap();
        for (name, text) in script["files"].as_object().into_iter().flatten() {
            sys::replace_file(&home.join("files").join(name), 0o600, text.as_str().unwrap().as_bytes()).unwrap();
        }
        seed(&config, script);
        let mut stage = Stage::new(Arc::new(config), clock);
        stage.streams.line = Some(made_up(Rc::clone(&scene)));
        Self {
            scene,
            stage: Rc::new(RefCell::new(stage)),
            tasks: TaskSet::new(&Cancel::new(), sys::report),
            pages: HashMap::new(),
            answers: HashMap::new(),
        }
    }

    /// Runs one operation beside the script and writes down how it ended.
    fn go<F>(&self, label: String, body: impl FnOnce(Cancel) -> F)
    where
        F: Future<Output = Result<(), Stop>> + 'static,
    {
        let scene = Rc::clone(&self.scene);
        self.tasks.spawn("step", |cancel| {
            let work = body(cancel);
            async move {
                match work.await {
                    Ok(()) => scene.trace(["done".into(), label.into()]),
                    Err(Stop::Cancelled) => scene.trace(["cancelled".into(), label.into()]),
                    Err(Stop::Failed(_)) => scene.trace(["failed".into(), label.into()]),
                }
                Ok(())
            }
        });
    }

    async fn line(&mut self, kind: &'static str, name: &str, app: bool) -> Sender {
        let slow = Rc::new(Cell::new(0.0));
        let io = FakeLine {
            kind,
            name: name.to_owned(),
            scene: Rc::clone(&self.scene),
            slow: Rc::clone(&slow),
            bytes: Vec::new(),
            draining: None,
        };
        let limits = Limits { max_message: 1 << 22, ping_every: 1e9, ping_timeout: 1e9, close_timeout: 10.0 };
        let (sender, incoming) = socket::open(io, limits, self.scene.clock.clone(), &Cancel::new()).await;
        let call = Arc::new(Call { target: Arc::from(&b"/ws"[..]), peer: IpAddr::from([127, 0, 0, 1]), headers: Default::default() });
        let page = Rc::new(Page { link: sender.clone(), call });
        self.pages.insert(name.to_owned(), Played { page, app, slow, _incoming: incoming });
        sender
    }

    async fn step(&mut self, n: usize, step: &Value) {
        let what = said(step, "do");
        let label = format!("{n} {what}");
        match what {
            "control" => {
                let sender = self.line("control", said(step, "name"), false).await;
                self.stage.borrow_mut().controls.push(sender);
            }
            "uncontrol" => {
                if let Some(gone) = self.pages.get(said(step, "name")) {
                    self.stage.borrow_mut().controls.retain(|one| !one.is(&gone.page.link));
                }
            }
            "slow" => self.pages[said(step, "name")].slow.set(step["s"].as_f64().unwrap()),
            _ => {
                let device = step.get("device").and_then(Value::as_str).unwrap_or("fold");
                let session = self.stage.borrow_mut().session(device);
                self.on_screen(step, what, label, session).await;
            }
        }
    }

    async fn on_screen(&mut self, step: &Value, what: &str, label: String, session: Rc<RefCell<Session>>) {
        let stage = Rc::clone(&self.stage);
        match what {
            "page" => {
                let (name, app) = (said(step, "name"), step.get("app").is_some_and(value::truthy));
                drop(self.line("page", name, app).await);
                let page = Rc::clone(&self.pages[name].page);
                let mut s = session.borrow_mut();
                let at = if app { s.pages.len() } else { s.pages.len().saturating_sub(s.apps) };
                s.pages.insert(at, page);
                s.apps = s.apps.saturating_add(usize::from(app));
            }
            "leave" => {
                let played = &self.pages[said(step, "name")];
                let mut s = session.borrow_mut();
                if let Some(at) = s.pages.iter().position(|one| Rc::ptr_eq(one, &played.page)) {
                    s.pages.remove(at);
                    s.apps = s.apps.saturating_sub(usize::from(played.app));
                }
            }
            "arrive" => {
                let page = Rc::clone(&self.pages[said(step, "page")].page);
                self.go(label, |cancel| async move { arrive(&stage, &session, &page, &cancel).await });
            }
            "touch" => {
                let page = Rc::clone(&self.pages[said(step, "page")].page);
                let message = step["msg"].as_object().unwrap().clone();
                self.go(label, |cancel| async move { touched(&stage, &session, page, message, &cancel).await });
            }
            "put" => {
                let (card, model) = (step["card"].clone(), said(step, "model").to_owned());
                self.go(label, |cancel| async move { put(&stage, &session, card, model, &cancel).await });
            }
            "away" => {
                let (id, kind) = (step.get("id").and_then(Value::as_str).map(str::to_owned), said(step, "kind").to_owned());
                self.go(label, |cancel| async move { away(&stage, &session, id, &kind, &cancel).await });
            }
            "support" => support(&stage, &session, step["state"].clone()),
            "queue" => queue(&stage, &session, step["jobs"].clone()),
            "navigation" => navigation(&stage, &session, step["msg"].as_object().unwrap()),
            "seen" => on_the_way(&session, step["seen"].clone()),
            "answer" => {
                let mut answer = Answer { req: step["req"].clone(), pop: Some(Popup { laid: None }), ..Answer::default() };
                answer.rules.data = step.get("data").cloned().unwrap_or_else(|| json!({}));
                answer.rules.now = cues(step.get("now"));
                self.answers.insert(said(step, "name").to_owned(), Rc::new(RefCell::new(answer)));
            }
            "popup" => {
                let answer = Rc::clone(&self.answers[said(step, "answer")]);
                if step.get("now").is_some() {
                    answer.borrow_mut().rules.now = cues(step.get("now"));
                }
                if let Some(data) = step.get("data") {
                    answer.borrow_mut().rules.data = data.clone();
                }
                self.go(label, |cancel| async move { put_popup(&stage, &session, &answer, &cancel).await });
            }
            "state" => {
                let device = session.borrow().device.clone();
                self.scene.trace(["state".into(), device.as_ref().into(), state(&session)]);
            }
            other => panic!("no step {other}"),
        }
    }
}

/// `dict(now)`: a cue that comes again takes the place of the one before it.
fn cues(now: Option<&Value>) -> Ordered<Option<String>, String> {
    let mut cues = Ordered::default();
    for pair in now.and_then(Value::as_array).into_iter().flatten() {
        cues.insert(pair[0].as_str().map(str::to_owned), pair[1].as_str().unwrap().to_owned());
    }
    cues
}

async fn play(home: PathBuf, script: &Value) -> Vec<String> {
    let mut course = Course::new(script, &home);
    let clock = course.scene.clock.clone();
    for (n, step) in script["steps"].as_array().unwrap().iter().enumerate() {
        let at = BASE + step["at"].as_f64().unwrap();
        if at > clock.mono() {
            clock.sleep_until(at).await;
        }
        course.step(n, step).await;
    }
    clock.sleep_until(BASE + script["until"].as_f64().unwrap()).await;
    let mut sessions = course.stage.borrow().sessions.clone();
    sessions.sort_by_key(|session| session.borrow().device.clone());
    for session in sessions {
        let device = session.borrow().device.clone();
        course.scene.trace(["state".into(), device.as_ref().into(), state(&session)]);
    }
    let config = Arc::clone(&course.stage.borrow().config);
    dump(&config, &course.scene);
    course.scene.over.set(true);
    course.tasks.cancel_and_join().await;
    SCENE.set(None);
    course.scene.entries.take()
}

/// Times are told to the hundredth. What happened at one instant on different lines, or was asked at one instant, has no
/// order: tasks that wake together run in either, and Python's threads in any.
fn settled(entries: &[String], fraction: &Regex) -> Vec<String> {
    let mut all: Vec<((u64, String), String)> = entries
        .iter()
        .map(|entry| {
            let entry = fraction.replace_all(entry, |found: &regex::Captures<'_>| format!("{:.2}", found[0].parse::<f64>().unwrap()));
            let parts: Value = serde_json::from_str(&entry).unwrap();
            let at = (parts[0].as_str().unwrap().parse::<f64>().unwrap() * 100.0).round();
            let channel = match parts[1].as_str().unwrap() {
                kind @ ("page" | "control") => format!("{kind} {}", parts[2]),
                _ => entry.clone().into_owned(),
            };
            ((format!("{at:012}").parse().unwrap(), channel), entry.into_owned())
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all.into_iter().map(|(_, entry)| entry).collect()
}

#[test]
fn the_table_does_what_the_python_did() -> io::Result<()> {
    let random = sys::env_var("VELODY_STAGE_TABLE_SCRIPTS").ok();
    let folder = random.as_ref().map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/table"), PathBuf::from);
    let mut files: Vec<PathBuf> = fs::read_dir(&folder)?.map(|entry| entry.map(|entry| entry.path())).collect::<io::Result<_>>()?;
    files.retain(|path| path.to_str().is_some_and(|path| path.ends_with(".json") && !path.ends_with(".trace.json")));
    files.sort();
    let fraction = Regex::new(r"-?\d+\.\d+(?:[eE][+-]?\d+)?").map_err(io::Error::other)?;
    let (mut played, mut entries, mut wrong) = (0, 0, Vec::new());
    for path in &files {
        let scripts: Vec<Value> = serde_json::from_slice(&fs::read(path)?)?;
        let traces: Vec<Vec<String>> = serde_json::from_slice(&fs::read(path.with_extension("trace.json"))?)?;
        assert_eq!(scripts.len(), traces.len(), "the trace is of other scripts: record it anew");
        for (script, python) in scripts.iter().zip(&traces) {
            // in memory: every write of the two databases waits for the disk
            let home = tempfile::tempdir_in("/dev/shm")?;
            let runtime = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build()?;
            let rust = LocalSet::new().block_on(&runtime, play(home.path().to_owned(), script));
            let (python, rust) = (settled(python, &fraction), settled(&rust, &fraction));
            played += 1;
            entries += python.len();
            if python != rust {
                if random.is_some() {
                    let both = json!({"scene": script["name"], "python": python, "rust": rust});
                    sys::replace_file(&path.with_extension("rust"), 0o600, &serde_json::to_vec(&both)?)?;
                }
                let at = python.iter().zip(&rust).position(|(a, b)| a != b).unwrap_or(python.len().min(rust.len()));
                let shown = |all: &[String]| all.get(at).map_or_else(String::new, |entry| entry.chars().take(700).collect());
                wrong.push(format!(
                    "{}: entry {at} of {} (rust {})\n  python {}\n  rust   {}",
                    script["name"],
                    python.len(),
                    rust.len(),
                    shown(&python),
                    shown(&rust)
                ));
            }
        }
    }
    sys::report(format_args!("table: {played} courses, {entries} entries, {} differ", wrong.len()));
    assert!(played > 0, "no scripts in {}", folder.display());
    let shown = wrong.len().min(12);
    assert!(wrong.is_empty(), "{} of {played} courses differ:\n{}", wrong.len(), wrong[..shown].join("\n"));
    Ok(())
}
