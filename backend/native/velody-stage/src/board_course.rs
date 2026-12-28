//! The board against the Python: `tests/scripts/board.json` is played on `board.rs` on a clock that is moved by hand, and
//! what it writes, calls and keeps, and when, is compared with `board.trace.json`, which the judge of S1 records from the
//! real `director.py`. Pages and the gateway's line are true sockets over a stream that is played. What other slices do
//! (the sky, the resting worlds, the table of cards) stands in here.

use super::{arrive, clear, leave, outside, present, question, receiving, record, refresh_sky, send, settle, show_watchers, tell, watch};
use crate::answer::Answer;
use crate::config::Config;
use crate::http::Call;
use crate::state::{Page, Session, Stage};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io;
use std::net::IpAddr;
use std::path::Path;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::task::LocalSet;
use velody_logic::director::Object;
use velody_logic::py::{date, num, value};
use velody_serve::socket::{self, Incoming, Limits, Sender, Utf8Bytes};
use velody_serve::{Cancel, Clock, Queue, Stop, Task, TaskSet};

const BASE: f64 = 1000.0;
const WALL: f64 = 1_830_000_000.0;
const SCRIPT: &str = include_str!("../tests/scripts/board.json");
const TRACE: &str = include_str!("../tests/scripts/board.trace.json");

/// What a course hands to the stand-ins and takes from them.
struct Scene {
    clock: Clock,
    entries: RefCell<Vec<Value>>,
    over: Cell<bool>,
    /// The forecast as the script has it now.
    weather: RefCell<Value>,
    /// Area -> the cues of the world that rests there.
    worlds: RefCell<HashMap<String, Vec<String>>>,
    away_takes: Cell<f64>,
}

impl Scene {
    fn trace(&self, what: impl IntoIterator<Item = Value>) {
        if !self.over.get() {
            let mut entry = vec![Value::from(format!("{:.2}", self.clock.mono() - BASE))];
            entry.extend(what);
            self.entries.borrow_mut().push(Value::Array(entry));
        }
    }
}

thread_local! {
    static SCENE: RefCell<Option<Rc<Scene>>> = const { RefCell::new(None) };
}

fn scene() -> Option<Rc<Scene>> {
    SCENE.with_borrow(Clone::clone)
}

/// `foresight`, as the script says while a course runs on this thread.
pub(super) mod foresight {
    use super::scene;
    use crate::state::Stage;
    use serde_json::Value;
    use std::cell::RefCell;
    use std::rc::Rc;
    use velody_logic::director::Object;
    use velody_logic::foresight::World;
    use velody_serve::{Cancel, Stop, until};

    pub(in crate::board) use crate::foresight::SKY_INTERVAL;

    pub(in crate::board) async fn forecast(stage: &Rc<RefCell<Stage>>, location: Value, cancel: &Cancel) -> Result<Object, Stop> {
        let Some(scene) = scene() else { return crate::foresight::forecast(stage, location, cancel).await };
        scene.trace(["forecast".into(), location]);
        let plan = scene.weather.borrow().clone();
        let sleeping = scene.clock.sleep(plan["delay"].as_f64().unwrap_or_default());
        // a forecast that does not hear the cancel: the board has to ask itself whether the place is still the same
        if plan.get("deaf").is_some() {
            sleeping.await;
        } else {
            until(cancel, sleeping).await?;
        }
        if plan.get("fail").is_some() {
            return Err(Stop::Failed("no sky".into()));
        }
        Ok(plan["answer"].as_object().cloned().unwrap_or_default())
    }

    pub(in crate::board) fn world(stage: &Rc<RefCell<Stage>>, hello: &Object, area: &str) -> Result<Option<World>, Stop> {
        let Some(scene) = scene() else { return crate::foresight::world(stage, hello, area) };
        scene.trace(["world".into(), area.into(), hello.get("w").cloned().unwrap_or(Value::Null)]);
        let resting = |cues| World { kind: String::new(), about: String::new(), shape: None, made: 0.0, cues, region: area.to_owned() };
        Ok(scene.worlds.borrow().get(area).cloned().map(resting))
    }

    pub(in crate::board) fn seen(stage: &Rc<RefCell<Stage>>) -> Result<(), Stop> {
        let Some(scene) = scene() else { return crate::foresight::seen(stage) };
        scene.trace(["seen".into()]);
        Ok(())
    }
}

/// `cards.Table`, as far as the board calls it.
pub(super) mod table {
    use super::scene;
    use crate::state::{Session, Stage};
    use serde_json::Value;
    use std::cell::RefCell;
    use std::rc::Rc;
    use velody_serve::{Cancel, Stop, until};

    pub(in crate::board) use crate::table::REPLY;

    pub(in crate::board) async fn away(
        stage: &Rc<RefCell<Stage>>,
        session: &Rc<RefCell<Session>>,
        id: Option<String>,
        kind: &str,
        cancel: &Cancel,
    ) -> Result<(), Stop> {
        let Some(scene) = scene() else { return crate::table::away(stage, session, id, kind, cancel).await };
        scene.trace(["away".into(), id.map_or(Value::Null, Value::from), kind.into()]);
        let takes = scene.away_takes.get();
        if takes > 0.0 {
            until(cancel, scene.clock.sleep(takes)).await?;
        }
        Ok(())
    }
}

/// The other end of a socket: what is written is taken at once, then the line may take its time to drain.
struct FakeLine {
    name: String,
    scene: Rc<Scene>,
    slow: Rc<Cell<f64>>,
    /// The server has let the socket go.
    cut: Rc<Cell<bool>>,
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
                self.scene.trace(["page".into(), self.name.as_str().into(), text.into()]);
            }
            self.bytes.drain(..end);
        }
    }
}

impl Drop for FakeLine {
    fn drop(&mut self) {
        if !self.scene.over.get() {
            self.cut.set(true);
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
    cut: Rc<Cell<bool>>,
    _incoming: Incoming,
}

struct Course {
    scene: Rc<Scene>,
    stage: Rc<RefCell<Stage>>,
    home: tempfile::TempDir,
    /// The operations of the script, and the tasks that stand for songs and answers.
    tasks: TaskSet,
    going: HashMap<String, Task>,
    pages: HashMap<String, Played>,
    watchers: HashMap<String, Queue<Utf8Bytes>>,
    answers: Vec<(String, Rc<RefCell<Answer>>)>,
    default_model: String,
    /// (at, name) of each recording, whose name holds the local time.
    recorded: Vec<(f64, String)>,
}

fn said<'a>(step: &'a Value, name: &str) -> &'a str {
    step[name].as_str().unwrap_or_default()
}

fn on(step: &Value, name: &str) -> bool {
    step.get(name).is_some_and(value::truthy)
}

impl Course {
    fn new(script: &Value) -> Self {
        let clock = Clock::by_hand(BASE, WALL);
        let scene = Rc::new(Scene {
            clock: clock.clone(),
            entries: RefCell::default(),
            over: Cell::new(false),
            weather: RefCell::new(json!({"delay": 0, "answer": {}})),
            worlds: RefCell::default(),
            away_takes: Cell::new(0.0),
        });
        SCENE.set(Some(Rc::clone(&scene)));
        let home = tempfile::tempdir().unwrap();
        let config = Self::config(home.path(), "");
        std::fs::create_dir_all(&config.recordings).unwrap();
        let mut stage = Stage::new(Arc::new(config), clock);
        stage.start = 5000;
        let mut course = Self {
            scene,
            stage: Rc::new(RefCell::new(stage)),
            home,
            tasks: TaskSet::new(&Cancel::new(), velody_logic::sys::report),
            going: HashMap::new(),
            pages: HashMap::new(),
            watchers: HashMap::new(),
            answers: Vec::new(),
            default_model: String::new(),
            recorded: Vec::new(),
        };
        course.default_model = script.get("device").and_then(Value::as_str).unwrap_or("fold").to_owned();
        course
    }

    fn config(home: &Path, default_model: &str) -> Config {
        let mut config = Config::at(home).unwrap();
        config.default_model = default_model.to_owned();
        config.models_file = home.join("models.json");
        config.recordings = home.join("recordings");
        config
    }

    fn session(&self, step: &Value) -> Rc<RefCell<Session>> {
        // `default_model` holds the device of the scene: a step may name another.
        let device = step.get("device").and_then(Value::as_str).unwrap_or(&self.default_model);
        self.stage.borrow_mut().session(device)
    }

    /// Runs one operation beside the script and writes down how it ended.
    fn go<F>(&mut self, label: String, body: impl FnOnce(Cancel) -> F)
    where
        F: Future<Output = Result<Value, Stop>> + 'static,
    {
        let scene = Rc::clone(&self.scene);
        let name = label.clone();
        let task = self.tasks.spawn("step", |cancel| {
            let work = body(cancel);
            async move {
                match work.await {
                    Ok(result) => scene.trace(["done".into(), name.into(), result]),
                    Err(Stop::Cancelled) => scene.trace(["cancelled".into(), name.into()]),
                    Err(Stop::Failed(_)) => scene.trace(["failed".into(), name.into()]),
                }
                Ok(())
            }
        });
        self.going.insert(label, task);
    }

    /// A task that runs until it is cancelled, and says so.
    fn forever(&self, name: &str) -> Task {
        let (scene, name) = (Rc::clone(&self.scene), name.to_owned());
        self.tasks.spawn("forever", |cancel| async move {
            cancel.cancelled().await;
            scene.trace(["task_cancelled".into(), name.into()]);
            Ok(())
        })
    }

    async fn line(&self, name: &str) -> (Sender, Incoming, Rc<Cell<f64>>, Rc<Cell<bool>>) {
        let (slow, cut) = (Rc::new(Cell::new(0.0)), Rc::new(Cell::new(false)));
        let io = FakeLine {
            name: name.to_owned(),
            scene: Rc::clone(&self.scene),
            slow: Rc::clone(&slow),
            cut: Rc::clone(&cut),
            bytes: Vec::new(),
            draining: None,
        };
        let limits = Limits { max_message: 1 << 22, ping_every: 1e9, ping_timeout: 1e9, close_timeout: 10.0 };
        let (sender, incoming) = socket::open(io, limits, self.scene.clock.clone(), &Cancel::new()).await;
        (sender, incoming, slow, cut)
    }

    async fn step(&mut self, step: &Value) {
        let what = said(step, "do");
        let label = step.get("label").and_then(Value::as_str).unwrap_or(what).to_owned();
        let stage = Rc::clone(&self.stage);
        match what {
            "weather" => *self.scene.weather.borrow_mut() = step.clone(),
            "world" => {
                let area = super::area(Some(&step["near"]).filter(|near| !near.is_null())).unwrap();
                let cues = step["cues"].as_array().unwrap().iter().map(|cue| cue.as_str().unwrap().to_owned()).collect();
                self.scene.worlds.borrow_mut().insert(area, cues);
            }
            "away_takes" => self.scene.away_takes.set(step["s"].as_f64().unwrap()),
            "control" => {
                let name = said(step, "name");
                let (sender, incoming, slow, cut) = self.line(name).await;
                stage.borrow_mut().controls.push(sender.clone());
                let call =
                    Arc::new(Call { target: Arc::from(&b"/control"[..]), peer: IpAddr::from([127, 0, 0, 1]), headers: Default::default() });
                let page = Rc::new(Page { link: sender, call });
                self.pages.insert(name.to_owned(), Played { page, app: false, slow, cut, _incoming: incoming });
            }
            "slow" => self.pages[said(step, "page")].slow.set(step["s"].as_f64().unwrap()),
            "cancel" => self.going[said(step, "label")].cancel(),
            "models" => self.models(step),
            "present" => {
                let devices: Vec<Value> = present(&stage).iter().map(|session| session.borrow().device.as_ref().into()).collect();
                self.scene.trace(["present".into(), devices.into()]);
            }
            _ => {
                let session = self.session(step);
                self.on_screen(step, what, label, session).await;
            }
        }
    }

    fn models(&mut self, step: &Value) {
        let default = step.get("default").and_then(Value::as_str).unwrap_or_default();
        self.stage.borrow_mut().config = Arc::new(Self::config(self.home.path(), default));
        let file = self.home.path().join("models.json");
        match step.get("file") {
            Some(Value::String(text)) => {
                std::fs::File::create(file).and_then(|mut at| io::Write::write_all(&mut at, text.as_bytes())).unwrap()
            }
            Some(_) => drop(std::fs::remove_file(file)),
            None => {}
        }
        let asked = [
            ("screen", super::screen_model(&self.stage)),
            ("cards", super::cards_model(&self.stage)),
            ("song", super::song_model(&self.stage)),
        ];
        for (which, model) in asked {
            self.scene.trace(["model".into(), which.into(), model.map_or(Value::Null, Value::from)]);
        }
    }

    async fn on_screen(&mut self, step: &Value, what: &str, label: String, session: Rc<RefCell<Session>>) {
        let stage = Rc::clone(&self.stage);
        match what {
            "page" => {
                let name = said(step, "name");
                let (sender, incoming, slow, cut) = self.line(name).await;
                let call =
                    Arc::new(Call { target: Arc::from(&b"/ws"[..]), peer: IpAddr::from([127, 0, 0, 1]), headers: Default::default() });
                let page = Rc::new(Page { link: sender, call });
                let app = on(step, "app");
                {
                    let mut s = session.borrow_mut();
                    let at = if app { s.pages.len() } else { s.pages.len().saturating_sub(s.apps) };
                    s.pages.insert(at, Rc::clone(&page));
                    s.apps = s.apps.saturating_add(usize::from(app));
                }
                self.pages.insert(name.to_owned(), Played { page, app, slow, cut, _incoming: incoming });
            }
            // `page_link`'s `finally`
            "leave_page" => {
                let played = &self.pages[said(step, "name")];
                {
                    let mut s = session.borrow_mut();
                    s.pages.retain(|one| !Rc::ptr_eq(one, &played.page));
                    s.apps = s.apps.saturating_sub(usize::from(played.app));
                    if s.pages.is_empty()
                        && let Some(sky) = &s.sky
                    {
                        sky.cancel();
                    }
                }
                let shape = session.borrow_mut().rules().shape();
                show_watchers(&session, &[shape]);
            }
            // `page_link`'s signal with `seen`
            "seen" => {
                let page = &self.pages[said(step, "page")].page;
                if session.borrow().pages.last().is_some_and(|last| Rc::ptr_eq(last, page)) {
                    let seen = step["seen"].clone();
                    self.go(label, |cancel| async move {
                        session.borrow_mut().rules.hello.insert("seen".to_owned(), seen.clone());
                        let shape = session.borrow_mut().rules().shape();
                        show_watchers(&session, &[shape]);
                        look_at_the_sky(&stage, &session);
                        if value::truthy(&seen) {
                            foresight::seen(&stage).unwrap();
                            let now = stage.borrow().clock.mono();
                            let over = {
                                let mut s = session.borrow_mut();
                                !s.resting && s.rules().over(now)
                            };
                            if over {
                                clear(&stage, &session, false, &cancel).await?;
                            }
                        }
                        Ok(Value::Null)
                    });
                }
            }
            "arrive" => {
                let page = Rc::clone(&self.pages[said(step, "page")].page);
                let hello = step["hello"].as_object().unwrap().clone();
                self.go(label, |cancel| async move {
                    arrive(&stage, &session, &page, hello, &cancel).await?;
                    // as `page_link` goes on
                    look_at_the_sky(&stage, &session);
                    Ok(Value::Null)
                });
            }
            "send" => {
                let message = step["msg"].as_object().unwrap().clone();
                let of = step.get("of").and_then(Value::as_i64);
                self.go(label, |cancel| async move { send(&stage, &session, message, of, &cancel).await.map(Value::from) });
            }
            "clear" => {
                let song = on(step, "song");
                self.go(label, |cancel| async move { clear(&stage, &session, song, &cancel).await.map(|()| Value::Null) });
            }
            "tell" => {
                let message = step["msg"].as_object().unwrap().clone();
                self.go(label, |cancel| async move { tell(&stage, message, &cancel).await.map(|()| Value::Null) });
            }
            "receiving" => {
                let there = on(step, "there");
                self.go(label, |_| async move {
                    receiving(&session, there).await;
                    Ok(Value::Null)
                });
            }
            "watcher" => {
                let (name, there) = (said(step, "name"), on(step, "on"));
                let news = self.watchers.entry(name.to_owned()).or_insert_with(Queue::unbounded).clone();
                let label = format!("{name} {}", if there { "True" } else { "False" });
                self.go(label, |cancel| async move { watch(&stage, &session, &news, there, &cancel).await.map(|()| Value::Null) });
            }
            "drain" => {
                let name = said(step, "watcher");
                while let Some(line) = self.watchers[name].try_get() {
                    self.scene.trace(["watcher".into(), name.into(), line.as_str().into()]);
                }
            }
            "question" => {
                if question(&stage, &session, step["req"].as_object().unwrap()).is_err() {
                    self.scene.trace(["failed".into(), label.into()]);
                }
            }
            "air" => {
                let news = super::air(&session, on(step, "on"));
                self.scene.trace(["air".into(), news.into()]);
            }
            "show" => show_watchers(&session, step["messages"].as_array().unwrap()),
            "outside" => outside(&stage, &session, step.get("place").cloned()),
            "sky" => refresh_sky(&stage, &session),
            "record" => {
                self.recorded.push((step["at"].as_f64().unwrap(), said(step, "name").to_owned()));
                record(&stage, &session, said(step, "name"), said(step, "model"));
            }
            "files" => self.files(),
            "answer" => {
                let name = said(step, "name");
                let answer = Rc::new(RefCell::new(Answer::default()));
                {
                    let mut a = answer.borrow_mut();
                    a.private = on(step, "private");
                    a.out.done.send_replace(on(step, "done"));
                    a.task = Some(self.forever(name));
                }
                session.borrow_mut().answers.push(Rc::clone(&answer));
                self.answers.push((name.to_owned(), answer));
            }
            "finish" => {
                self.answer(said(step, "answer")).unwrap().borrow().out.done.send_replace(true);
            }
            "settle" => settle(&session, self.answer(said(step, "but")).as_ref()),
            "leave" => leave(&stage, &session, self.answer(said(step, "but")).as_ref()),
            "lecture" => {
                let lecture = crate::lesson::new(&stage, &session, String::new(), step["req"].clone());
                (lecture.borrow_mut().begun, lecture.borrow_mut().over) = (on(step, "begun"), on(step, "over"));
                session.borrow_mut().lecture = Some(lecture);
            }
            "speaks" => session.borrow_mut().speaks_in = Some(step["value"].clone()),
            "play" => {
                let task = Some(self.forever(said(step, "name")));
                let mut s = session.borrow_mut();
                if said(step, "slot") == "play" { s.play = task } else { s.making = task }
            }
            "resting" => session.borrow_mut().resting = on(step, "value"),
            "state" => {
                let state = self.state(&session);
                self.scene.trace(["state".into(), state]);
            }
            other => panic!("no step {other}"),
        }
    }

    fn answer(&self, name: &str) -> Option<Rc<RefCell<Answer>>> {
        self.answers.iter().find(|(had, _)| had == name).map(|(_, answer)| Rc::clone(answer))
    }

    fn files(&self) {
        let folder = self.stage.borrow().config.recordings.clone();
        let mut files: Vec<(String, String)> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap())
            .map(|entry| (entry.file_name().into_string().unwrap(), std::fs::read_to_string(entry.path()).unwrap()))
            .collect();
        for (at, name) in &self.recorded {
            let stamp = date::strftime_system("%m%d-%H%M%S", WALL + at).unwrap();
            for (file, _) in &mut files {
                *file = file.replace(&format!("{name}-{stamp}-"), &format!("{name}-<local>-"));
            }
        }
        files.sort();
        for (file, text) in files {
            let lines: Vec<Value> = text.split('\n').map(Value::from).collect();
            self.scene.trace(["file".into(), file.into(), lines.into()]);
        }
    }

    /// What the board keeps of a screen.
    fn state(&self, session: &Rc<RefCell<Session>>) -> Value {
        let line = |message: &Object| num::json_dumps(&Value::Object(message.clone()), false, false, false);
        let at = |at: f64| format!("{:.2}", at - BASE);
        let task = |task: &Option<Task>| match task {
            None => "none",
            Some(task) if task.is_done() => "done",
            Some(_) => "running",
        };
        let mut s = session.borrow_mut();
        let rules = s.rules().clone();
        let named = |answer: &Rc<RefCell<Answer>>| self.answers.iter().find(|(_, had)| Rc::ptr_eq(had, answer)).unwrap().0.clone();
        let pages: Vec<&str> =
            s.pages.iter().map(|page| self.pages.iter().find(|(_, had)| Rc::ptr_eq(&had.page, page)).unwrap().0.as_str()).collect();
        let mut cut: Vec<&str> = self.pages.iter().filter(|(_, had)| had.cut.get()).map(|(name, _)| name.as_str()).collect();
        cut.sort_unstable();
        json!({
            "moment": rules.moment,
            "at": if rules.at == 0.0 { "never".to_owned() } else { at(rules.at) },
            "resting": s.resting,
            "inherited": s.inherited,
            "on_air": rules.on_air,
            "cast_there": rules.cast_there,
            "there": s.there.is_cancelled(),
            "hello": line(&rules.hello),
            "board": rules.board.0.iter().map(|(key, message)| json!([key, line(message)])).collect::<Vec<_>>(),
            "screen": rules.screen.iter().map(|(id, said)| json!([id, said])).collect::<Vec<_>>(),
            "asked": rules.asked_now.as_ref().map(line),
            "asked_until": rules.asked_now.as_ref().map(|_| at(rules.asked_until)),
            "rest_region": s.board.rest_region,
            "location": rules.location,
            "neighbourhood": rules.neighbourhood,
            "outside_until": if rules.outside_until == 0.0 { "never".to_owned() } else { at(rules.outside_until) },
            "answers": s.answers.iter().map(|a| json!([named(a), a.borrow().out.stop.is_cancelled()])).collect::<Vec<_>>(),
            "speaks_in": s.speaks_in,
            "lecture": s.lecture.is_some(),
            "play": task(&s.play),
            "making": task(&s.making),
            "sky": task(&s.sky),
            "pages": pages,
            "watchers": s.watchers.len(),
            "cut": cut,
        })
    }
}

/// The sky is looked at again after a page's word, as `page_link` does it.
fn look_at_the_sky(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) {
    let asked = {
        let s = session.borrow();
        s.rules.neighbourhood.as_ref().is_some_and(value::truthy) || s.sky.is_some()
    };
    if asked {
        refresh_sky(stage, session);
    }
}

async fn played(script: &Value) -> Vec<Value> {
    let mut course = Course::new(script);
    let clock = course.scene.clock.clone();
    for step in script["steps"].as_array().unwrap() {
        let at = BASE + step["at"].as_f64().unwrap();
        if at > clock.mono() {
            clock.sleep_until(at).await;
        }
        course.step(step).await;
    }
    clock.sleep_until(BASE + script["until"].as_f64().unwrap()).await;
    course.scene.over.set(true);
    course.tasks.cancel_and_join().await;
    SCENE.set(None);
    course.scene.entries.take()
}

#[test]
fn the_board_does_what_the_python_did() {
    let scripts: Value = serde_json::from_str(SCRIPT).unwrap();
    let traces: Value = serde_json::from_str(TRACE).unwrap();
    let scripts = scripts["scenes"].as_array().unwrap();
    assert_eq!(scripts.len(), traces.as_object().unwrap().len(), "the trace is of other scripts: record it anew");
    let mut wrong = Vec::new();
    for script in scripts {
        let name = said(script, "name");
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap();
        let got = LocalSet::new().block_on(&runtime, played(script));
        let python = traces[name].as_array().unwrap();
        if &got != python {
            let at = got.iter().zip(python).position(|(a, b)| a != b).unwrap_or(got.len().min(python.len()));
            wrong.push(format!(
                "{name}: entry {at} of {} (python {})\n  python {}\n  rust   {}",
                got.len(),
                python.len(),
                python.get(at).map_or_else(String::new, Value::to_string),
                got.get(at).map_or_else(String::new, Value::to_string),
            ));
        }
    }
    assert!(wrong.is_empty(), "{} of {} scenes differ:\n{}", wrong.len(), scripts.len(), wrong.join("\n"));
}
