//! S10, second half, the new side: the choice of a model, the hand of a play and the parts of a taste. The old side is
//! `tools/native/world/slices/moves.py`; the listener for tastes is a stand-in on both sides, the models are the real line or a
//! script on a paused clock.

use crate::models::stage as models;
#[path = "../../velody-stage/src/direction/acting.rs"]
mod acting;
#[path = "../../velody-stage/src/direction/choreo.rs"]
mod choreo;
#[path = "../../velody-stage/src/direction/kit.rs"]
mod kit;
#[path = "../../velody-stage/src/direction/sing_along.rs"]
mod sing_along;
#[path = "../../velody-stage/src/direction/styles.rs"]
mod styles;
#[path = "../../velody-stage/src/direction/taste.rs"]
mod taste;

use kit::{Kit, Later, Palate};
use models::{Line, Models, Process};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use tokio::task::LocalSet;
use velody_logic::director::Object;
use velody_logic::sys;
use velody_out::net::{OutError, StreamEvent};
use velody_serve::{Cancel, Chance, Clock, Stop, TaskSet, until};

const CHAT: &str = "http://127.0.0.1:10100/v1/chat/completions";
/// Where the clock of a script begins.
const BEGAN: f64 = 1000.0;
/// What never comes: as far off as the old side has it.
const NEVER: f64 = 1e5;

/// What happened, each with when.
#[derive(Clone)]
struct Log {
    clock: Clock,
    entries: Rc<RefCell<Vec<Value>>>,
}

impl Log {
    fn add(&self, what: Value) {
        let at = ((self.clock.mono() - BEGAN) * 1000.0).round() / 1000.0;
        self.entries.borrow_mut().push(json!([at, what]));
    }
}

/// The listener as a script says: per asking `[seconds, answer]`, the last for all that follow. An answer that is null
/// ends without one, one with an `error` fails, and "hang" never comes.
struct Tongue {
    script: Vec<Value>,
    asked: Cell<usize>,
    log: Log,
}

impl Palate for Tongue {
    fn ask(&self, question: Object, cancel: Cancel) -> Later<Result<Option<Object>, Stop>> {
        let n = self.asked.get();
        self.asked.set(n.saturating_add(1));
        self.log.add(json!(["ask", question]));
        let step = self.script.get(n).or_else(|| self.script.last()).cloned().unwrap_or_default();
        let clock = self.log.clock.clone();
        Box::pin(async move {
            let answer = step.get(1).cloned().unwrap_or_default();
            let after = step.get(0).and_then(Value::as_f64).unwrap_or(0.0);
            let after = if answer == "hang" { NEVER } else { after };
            until(&cancel, clock.sleep(after)).await?;
            let Value::Object(answer) = answer else { return Ok(None) };
            if let Some(why) = answer.get("error") {
                return Err(Stop::Failed(velody_logic::py::value::str(why).into()));
            }
            let mut told = Object::from_iter([("id".to_owned(), json!(n)), ("took".to_owned(), json!(0.4))]);
            told.extend(answer);
            Ok(Some(told))
        })
    }
}

fn home() -> PathBuf {
    sys::home_dir()
}

fn web() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../stage/web"))
}

fn kit_of(line: Option<Line>, clock: Clock, palate: Rc<dyn Palate>) -> Kit {
    let mut models = Models::new(Process::default(), clock, CHAT);
    if let Some(line) = line {
        models.line = line;
    }
    let mut kit = Kit::new(models, home().join(".config/velody/models.json"), web(), palate);
    kit.chance = Chance::First;
    kit
}

/// What one case keeps between its calls.
pub(crate) struct State {
    kit: Rc<Kit>,
    loop_thread: LocalSet,
}

impl State {
    pub(crate) fn new() -> Self {
        let log = Log { clock: Clock::system(), entries: Rc::default() };
        let palate = Rc::new(Tongue { script: Vec::new(), asked: Cell::default(), log });
        Self { kit: Rc::new(kit_of(None, Clock::system(), palate)), loop_thread: LocalSet::new() }
    }

    /// Waits for what goes on after the answer.
    pub(crate) async fn settle(&self) {
        self.loop_thread.run_until(self.kit.models.tables.settle()).await;
    }
}

fn arg(args: &[Value], at: usize) -> &Value {
    args.get(at).unwrap_or(&Value::Null)
}

fn field<'a>(spec: &'a Value, name: &str) -> &'a Value {
    spec.get(name).unwrap_or(&Value::Null)
}

fn object(value: &Value) -> Object {
    value.as_object().cloned().unwrap_or_default()
}

fn sheet_of(value: &Value) -> BTreeMap<String, String> {
    serde_json::from_value(value.clone()).unwrap_or_default()
}

fn told<T: serde::Serialize>(result: Result<T, Stop>) -> Value {
    match result {
        Ok(of) => json!({"got": of}),
        Err(Stop::Cancelled) => json!({"got": "cancelled"}),
        Err(Stop::Failed(why)) => {
            sys::report(format_args!("moves: {why}"));
            json!({"raises": "failed"})
        }
    }
}

/// `choreo.plan` or `sing_along.choose`, by their arguments.
async fn asked(kit: &Kit, which: &str, args: &[Value], cancel: &Cancel) -> Result<Value, Stop> {
    if which == "plan" {
        let words: BTreeMap<i64, String> = serde_json::from_value(arg(args, 2).clone())?;
        let sections = arg(args, 1).as_array().cloned().unwrap_or_default();
        let beats = arg(args, 4).as_object();
        let chosen = kit.plan(&object(arg(args, 0)), &sections, &words, &sheet_of(arg(args, 3)), beats, cancel).await?;
        Ok(Value::Object(chosen))
    } else {
        let lines = arg(args, 1).as_array().cloned().unwrap_or_default();
        let chosen = kit.choose_moment(&object(arg(args, 0)), lines, arg(args, 2).clone(), &sheet_of(arg(args, 3)), cancel).await?;
        Ok(chosen.unwrap_or_default())
    }
}

/// The model stream a script describes: per model, what its first, second, ... call does, the last for all that follow.
fn scripted(scripts: Value, log: Log) -> Line {
    let calls = Rc::new(RefCell::new(HashMap::<String, usize>::new()));
    Rc::new(move |request, stop, mut heard| {
        let n = {
            let mut calls = calls.borrow_mut();
            let n = calls.entry(request.model.clone()).or_default();
            *n = n.saturating_add(1);
            n.saturating_sub(1)
        };
        let words: Vec<&Value> = request.messages.iter().filter_map(|message| message.get("content")).collect();
        log.add(json!(["call", request.model, request.max_tokens, request.effort, words]));
        let all = scripts.get(&request.model).and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        let steps = all.get(n).or_else(|| all.last()).and_then(Value::as_array).cloned().unwrap_or_default();
        let (log, model) = (log.clone(), request.model);
        Box::pin(async move {
            for step in steps {
                log.clock.sleep(step.get(0).and_then(Value::as_f64).unwrap_or(0.0)).await;
                let kind = step.get(1).and_then(Value::as_str).unwrap_or("");
                match kind {
                    "refused" => return Err(OutError::ModelRefused { status: 500, body: "no".to_owned(), retry_after: None }),
                    "hang" => log.clock.sleep(NEVER).await,
                    _ if stop.is_cancelled() => {
                        log.add(json!(["stopped", model]));
                        return Ok(());
                    }
                    "text" => heard(StreamEvent::Delta(step.get(2).and_then(Value::as_str).unwrap_or("").to_owned())),
                    "end" => return Ok(()),
                    "cut" => return Err(OutError::Incomplete("cut".to_owned())),
                    _ => return Err(OutError::Decode("odd".to_owned())),
                }
            }
            Ok(())
        })
    })
}

/// A script: the clock moves only when everybody waits.
async fn paused<F: Future<Output = Vec<Value>>>(run: impl FnOnce(Log) -> F) -> Value {
    tokio::time::pause();
    // the timer counts whole milliseconds: begin on one, so that every time of the script is exact
    tokio::time::sleep(Duration::from_millis(1)).await;
    let log = Log { clock: Clock::by_hand(BEGAN, 0.0), entries: Rc::default() };
    let tasks = LocalSet::new();
    let entries = tasks.run_until(run(log)).await;
    tokio::time::resume();
    Value::Array(entries)
}

/// Cancels `cancel` at `at`, if the script says so.
fn cancel_at(at: &Value, cancel: &Cancel, clock: &Clock) {
    if let Some(at) = at.as_f64() {
        let (cancel, clock) = (cancel.clone(), clock.clone());
        drop(sys::local(async move {
            clock.sleep_until(BEGAN + at).await;
            cancel.cancel();
        }));
    }
}

async fn course(spec: Value, log: Log) -> Vec<Value> {
    let line = scripted(spec.get("models").cloned().unwrap_or_default(), log.clone());
    let palate = Rc::new(Tongue { script: Vec::new(), asked: Cell::default(), log: log.clone() });
    let kit = kit_of(Some(line), log.clock.clone(), palate);
    let cancel = Cancel::new();
    cancel_at(field(&spec, "cancel"), &cancel, &log.clock);
    let args = field(&spec, "args").as_array().cloned().unwrap_or_default();
    let which = field(&spec, "which").as_str().unwrap_or("").to_owned();
    let result = told(asked(&kit, &which, &args, &cancel).await);
    log.add(json!(["result", result]));
    // what is read on after the answer
    kit.models.tables.settle().await;
    log.entries.take()
}

async fn taste_course(spec: Value, log: Log) -> Vec<Value> {
    let script = field(&spec, "palate").as_array().cloned().unwrap_or_default();
    let palate = Rc::new(Tongue { script, asked: Cell::default(), log: log.clone() });
    let kit = Rc::new(kit_of(None, log.clock.clone(), palate));
    let cancel = Cancel::new();
    cancel_at(field(&spec, "cancel"), &cancel, &log.clock);
    let track = Rc::new(RefCell::new(object(field(&spec, "track"))));
    if let Some(late) = field(&spec, "late").as_array() {
        let (at, fields) = (late.first().and_then(Value::as_f64).unwrap_or(0.0), object(late.get(1).unwrap_or(&Value::Null)));
        let (track, clock) = (Rc::clone(&track), log.clock.clone());
        drop(sys::local(async move {
            clock.sleep_until(BEGAN + at).await;
            track.borrow_mut().extend(fields);
        }));
    }
    let beats = {
        let (beats, log) = (field(&spec, "beats").clone(), log.clone());
        Box::pin(async move {
            log.add(json!(["beats asked"]));
            let after = beats.get(0).and_then(Value::as_f64);
            log.clock.sleep(after.unwrap_or(NEVER)).await;
            log.add(json!(["beats"]));
            object(beats.get(1).unwrap_or(&Value::Null))
        })
    };
    let singers = TaskSet::new(&Cancel::new(), sys::report);
    let singing = field(&spec, "singing").as_f64().map(|after| {
        let clock = log.clock.clone();
        singers.spawn("singing", |_cancel| async move {
            clock.sleep(after).await;
            Ok(())
        })
    });
    let leave = field(&spec, "leave").as_u64();
    let kept = Rc::clone(&track);
    let mut parts = kit.taste_of(Box::new(move || kept.borrow().clone()), beats, singing, &cancel);
    let mut count = 0_u64;
    loop {
        match until(&cancel, parts.recv()).await {
            Err(_) => {
                log.add(json!(["cancelled"]));
                break;
            }
            Ok(None) => {
                log.add(json!(["end"]));
                break;
            }
            Ok(Some(Ok(told))) => log.add(json!(["told", told])),
            Ok(Some(Err(_))) => log.add(json!(["raised"])),
        }
        count = count.saturating_add(1);
        if leave.is_some_and(|leave| count >= leave) {
            break;
        }
    }
    drop(parts);
    // what would still be asked after the end would be a fault
    log.clock.sleep(3.0 * NEVER).await;
    kit.tasks.cancel_and_join().await;
    log.entries.take()
}

async fn answer(state: &State, name: &str, args: &[Value]) -> io::Result<Value> {
    let kit = &state.kit;
    Ok(match name {
        "moves.by_rule" => {
            let sheet = arg(args, 1).as_object().map(|_| sheet_of(arg(args, 1)));
            told(velody_logic::choreo::by_rule(&object(arg(args, 0)), sheet.as_ref()).map_err(Stop::from))
        }
        "moves.made" => told(kit.repertoire().and_then(|known| Ok(known.made(&object(arg(args, 0)), &object(arg(args, 1)))?))),
        // as `asyncio.run` of the old side: back when the calls that are read on have ended
        "moves.plan" | "moves.choose" => {
            let result = asked(kit, name.strip_prefix("moves.").unwrap_or_default(), args, &Cancel::new()).await;
            kit.models.tables.settle().await;
            told(result)
        }
        "moves.styles" => {
            let mut chosen = Vec::new();
            for one in arg(args, 0).as_array().into_iter().flatten() {
                let looks: Vec<String> = serde_json::from_value(one.get(2).cloned().unwrap_or_default())?;
                let word = |at: usize| one.get(at).and_then(Value::as_str).unwrap_or("");
                chosen.push(kit.choose_style(word(0), word(1), &looks).map_err(|_stop| io::Error::other("no style"))?);
            }
            json!({"got": chosen})
        }
        "moves.genres" => json!({"got": velody_logic::song_styles::genres_asked()}),
        "moves.feelings" => told(kit.feelings()),
        "moves.course" => {
            let spec = arg(args, 0).clone();
            json!({"got": paused(|log| course(spec, log)).await})
        }
        "moves.taste" => {
            let spec = arg(args, 0).clone();
            json!({"got": paused(|log| taste_course(spec, log)).await})
        }
        _ => json!({"not_asked": format!("no call {name}")}),
    })
}

pub(crate) async fn call(state: &State, name: &str, args: &[Value]) -> Value {
    match state.loop_thread.run_until(answer(state, name, args)).await {
        Ok(of) => of,
        Err(why) => json!({"not_asked": why.to_string()}),
    }
}
