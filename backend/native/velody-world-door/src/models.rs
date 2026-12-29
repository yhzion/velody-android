//! O2, the new side: `stage/models.py` and `lookup._said` as their callers use them, over the real line or as a script says on a
//! paused clock. The old side is `kit/world/slices/models.py`; the two say their answers in the same words.

#[path = "../../velody-stage/src/models.rs"]
pub(crate) mod stage;

use serde_json::{Value, json};
use stage::{Failed, Line, Models, Process, Request, Said, Who};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;
use tokio::task::LocalSet;
use velody_logic::sys;
use velody_out::net::{OutError, StreamEvent};
use velody_serve::{Cancel, Clock};

const CHAT: &str = "http://127.0.0.1:10100/v1/chat/completions";
/// Where the clock of a script begins.
const BEGAN: f64 = 1000.0;

/// What one case keeps between its calls.
pub(crate) struct State {
    models: Models,
    /// Where the calls that are read on live.
    loop_thread: LocalSet,
}

impl State {
    pub(crate) fn new() -> Self {
        Self { models: Models::new(Process::default(), Clock::system(), CHAT), loop_thread: LocalSet::new() }
    }

    pub(crate) fn models(&self) -> &Models {
        &self.models
    }

    /// Runs where the calls that are read on live.
    pub(crate) async fn run<F: std::future::Future>(&self, future: F) -> F::Output {
        self.loop_thread.run_until(future).await
    }

    /// Waits for what goes on after the answer.
    pub(crate) async fn settle(&self) {
        self.loop_thread.run_until(self.models.tables.settle()).await;
    }
}

fn kind(why: &OutError) -> Value {
    if let OutError::ModelRefused { status, retry_after, .. } = why {
        json!({"raises": "refused", "status": status, "retry_after": retry_after})
    } else if let OutError::Declined(_) = why {
        json!({"raises": "declined"})
    } else if let OutError::Decode(_) = why {
        json!({"raises": "unreadable"})
    } else {
        json!({"raises": "network"})
    }
}

fn raised(failed: &Failed) -> Value {
    match failed {
        Failed::Call(why) => kind(why),
        Failed::Silent => json!({"raises": "silent"}),
        Failed::Nobody => json!({"raises": "nobody"}),
    }
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or("")
}

fn number(value: &Value, name: &str) -> Option<f64> {
    value.get(name).and_then(Value::as_f64)
}

fn flag(value: &Value, name: &str) -> bool {
    value.get(name).and_then(Value::as_bool).unwrap_or(false)
}

fn items(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn tokens(value: Option<&Value>) -> u32 {
    value.and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).unwrap_or(100)
}

/// To the millisecond: the times of a script are whole ones.
fn millis(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

/// The `who` of a script, as the adapter's.
struct Asker {
    spec: Value,
    name: String,
    rank: Cell<i64>,
    stop: Cancel,
    heard: Cell<usize>,
    queued: Cell<f64>,
    spoken_by: RefCell<String>,
}

impl Who for Asker {
    fn model(&self) -> String {
        text(&self.spec, "model").to_owned()
    }
    fn system(&self) -> String {
        text(&self.spec, "system").to_owned()
    }
    fn prompt(&self) -> String {
        format!("{}:{}", self.name, self.heard.get())
    }
    fn limit(&self) -> u32 {
        tokens(self.spec.get("limit"))
    }
    fn eager(&self) -> bool {
        flag(&self.spec, "eager")
    }
    fn hurried(&self) -> bool {
        flag(&self.spec, "hurried")
    }
    fn rank(&self) -> i64 {
        self.rank.get()
    }
    fn stop(&self) -> Cancel {
        self.stop.clone()
    }
    fn queued(&self, seconds: f64) {
        self.queued.set(self.queued.get() + seconds);
    }
    fn spoken_by(&self, model: &str) {
        model.clone_into(&mut self.spoken_by.borrow_mut());
    }
}

/// What happened, each with when and to whom.
#[derive(Clone)]
struct Log {
    clock: Clock,
    entries: Rc<RefCell<Vec<(f64, String, Value)>>>,
}

impl Log {
    fn add(&self, who: &str, what: Value) {
        self.entries.borrow_mut().push((millis(self.clock.mono() - BEGAN), who.to_owned(), what));
    }

    /// By time and asker, where `timed`; else by asker. What one asker saw keeps its order.
    fn told(&self, timed: bool) -> Value {
        let mut entries = self.entries.take();
        entries.sort_by(|a, b| (if timed { a.0.total_cmp(&b.0) } else { std::cmp::Ordering::Equal }).then_with(|| a.1.cmp(&b.1)));
        entries.into_iter().map(|(at, who, what)| json!([if timed { at } else { 0.0 }, who, what])).collect()
    }
}

async fn listen(models: &Models, asker: Rc<Asker>, log: &Log) -> Value {
    let mut speech = models.speak(Rc::clone(&asker) as Rc<dyn Who>);
    loop {
        match speech.next().await {
            Ok(Some(Said::Text(said))) => {
                asker.heard.set(asker.heard.get().saturating_add(1));
                log.add(&asker.name, json!(["text", said]));
            }
            Ok(Some(Said::Anew)) => log.add(&asker.name, json!(["anew"])),
            Ok(None) => return Value::Null,
            Err(failed) => return raised(&failed),
        }
    }
}

/// Several who ask at their own times (`spec.askers`), with what is done to them meanwhile, and `spec.probes`: the line-up
/// of a model at a time.
async fn play(models: Models, log: Log, spec: &Value, timed: bool) {
    let began = models.clock.mono();
    let tasks = LocalSet::new();
    tasks
        .run_until(async {
            let mut running = Vec::new();
            for one in items(spec.get("askers")) {
                let asker = Rc::new(Asker {
                    spec: one.clone(),
                    name: text(one, "who").to_owned(),
                    rank: Cell::new(one.get("rank").and_then(Value::as_i64).unwrap_or(0)),
                    stop: Cancel::new(),
                    heard: Cell::default(),
                    queued: Cell::default(),
                    spoken_by: RefCell::new(text(one, "model").to_owned()),
                });
                let (stop_at, promote_at) = (number(one, "stop"), number(one, "promote"));
                for (at, promote) in [(stop_at, false), (promote_at, true)] {
                    let Some(at) = at else { continue };
                    let (asker, models) = (Rc::clone(&asker), models.clone());
                    running.push(sys::local(async move {
                        models.clock.sleep_until(began + at).await;
                        if promote {
                            asker.rank.set(0);
                            models.tables.promoted();
                        } else {
                            asker.stop.cancel();
                        }
                    }));
                }
                let (models, log, at, cancel_at) = (models.clone(), log.clone(), number(one, "at").unwrap_or(0.0), number(one, "cancel"));
                running.push(sys::local(async move {
                    models.clock.sleep_until(began + at).await;
                    let asked = listen(&models, Rc::clone(&asker), &log);
                    let ended = match cancel_at {
                        Some(cancel) => {
                            let left = began + cancel - models.clock.mono();
                            models.clock.timeout(left, asked).await.unwrap_or_else(|_late| json!("cancelled"))
                        }
                        None => asked.await,
                    };
                    // how long it stood in line is compared where time is exact
                    let queued = if timed { millis(asker.queued.get()) } else { 0.0 };
                    log.add(&asker.name, json!(["end", ended, *asker.spoken_by.borrow(), queued]));
                }));
            }
            for probe in items(spec.get("probes")) {
                let at = probe.get(0).and_then(Value::as_f64).unwrap_or(0.0);
                let model = probe.get(1).and_then(Value::as_str).unwrap_or("").to_owned();
                let (models, log) = (models.clone(), log.clone());
                running.push(sys::local(async move {
                    models.clock.sleep_until(began + at).await;
                    log.add("~", json!(["line_up", models.line_up(&model)]));
                }));
            }
            // A fault that leaves somebody waiting for ever is to be told, not waited out: on a script's clock this costs nothing.
            let patience = if timed { 1e6 } else { 40.0 };
            for task in running {
                match models.clock.timeout(patience, task).await {
                    Ok(Ok(())) => {}
                    Ok(Err(why)) => log.add("~", json!(["died", why.to_string()])),
                    Err(_late) => log.add("~", json!(["hung"])),
                }
            }
        })
        .await;
}

/// The model stream a script describes: per model, what its first, second, ... call does, the last for all that follow. With
/// `own`, each asker counts its calls for itself, so that two calls of one instant do not depend on which came first.
fn scripted(scripts: Value, own: bool, clock: Clock, log: Log) -> Line {
    let calls = Rc::new(RefCell::new(HashMap::<(String, String), usize>::new()));
    Rc::new(move |request, stop, mut heard| {
        let prompt = request.messages.get(1).map(|message| text(message, "content").to_owned()).unwrap_or_default();
        let who = prompt.split(':').next().unwrap_or_default().to_owned();
        let n = {
            let mut calls = calls.borrow_mut();
            let n = calls.entry((request.model.clone(), if own { who.clone() } else { String::new() })).or_default();
            *n = n.saturating_add(1);
            let asker = if own { who.get(1..).and_then(|i| i.parse().ok()).unwrap_or(0) } else { 0 };
            n.saturating_sub(1).saturating_add(asker)
        };
        log.add(&who, json!(["call", request.model, prompt]));
        let all = items(scripts.get(&request.model));
        let steps = all.get(n).or_else(|| all.last()).map(|steps| items(Some(steps)).to_vec());
        let steps = steps.unwrap_or_else(|| items(Some(&json!([[0.53, "taken"], [0.53, "text", "ok"], [0.13, "end"]]))).to_vec());
        let (clock, model) = (clock.clone(), request.model);
        let late = u32::try_from(n).map_or(0.0, f64::from) / 10.0;
        Box::pin(async move {
            for step in steps {
                // every call slower than the one before it, as the adapter does
                clock.sleep(step.get(0).and_then(Value::as_f64).unwrap_or(0.0) + late).await;
                let kind = step.get(1).and_then(Value::as_str).unwrap_or("");
                match kind {
                    "taken" => heard(StreamEvent::Taken),
                    "refused" => {
                        let status = step.get(2).and_then(Value::as_u64).and_then(|n| u16::try_from(n).ok()).unwrap_or(500);
                        let retry_after = step.get(3).and_then(Value::as_f64);
                        return Err(OutError::ModelRefused { status, body: "no".to_owned(), retry_after });
                    }
                    "hang" => clock.sleep(1e7).await,
                    _ if stop.is_cancelled() => return Ok(()),
                    "text" => heard(StreamEvent::Delta(step.get(2).and_then(Value::as_str).unwrap_or("").to_owned())),
                    "end" => return Ok(()),
                    "cut" => return Err(OutError::Incomplete("cut".to_owned())),
                    "declined" => return Err(OutError::Declined(format!("{model} declined"))),
                    _ => return Err(OutError::Decode("odd".to_owned())),
                }
            }
            Ok(())
        })
    })
}

async fn script(spec: &Value) -> Value {
    tokio::time::pause();
    // the timer counts whole milliseconds: begin on one, so that every time of the script is exact
    tokio::time::sleep(Duration::from_millis(1)).await;
    let clock = Clock::by_hand(BEGAN, 0.0);
    let log = Log { clock: clock.clone(), entries: Rc::default() };
    let line = scripted(spec.get("models").cloned().unwrap_or_default(), flag(spec, "own"), clock.clone(), log.clone());
    let models = Models { tables: Process::default(), clock, url: CHAT.into(), line };
    play(models, log.clone(), spec, true).await;
    tokio::time::resume();
    log.told(true)
}

async fn stream(models: &Models, args: &[Value]) -> Value {
    let word = |at: usize| args.get(at).and_then(Value::as_str);
    let request = Request {
        model: word(0).unwrap_or(""),
        system: word(1).unwrap_or(""),
        user: args.get(2).cloned().unwrap_or_default(),
        max_tokens: tokens(args.get(3)),
        effort: word(4),
        hurried: args.get(5).and_then(Value::as_bool).unwrap_or(false),
    };
    let pieces = Rc::<RefCell<Vec<String>>>::default();
    let taken = Rc::<Cell<u32>>::default();
    let (heard, accepted) = (Rc::clone(&pieces), Rc::clone(&taken));
    let call = models.stream(request, Cancel::new(), move |event| match event {
        StreamEvent::Taken => accepted.set(accepted.get().saturating_add(1)),
        StreamEvent::Delta(piece) => heard.borrow_mut().push(piece),
    });
    let raised = match call.await {
        Ok(()) => Value::Null,
        Err(why) => kind(&why),
    };
    json!({"got": {"pieces": pieces.take(), "taken": taken.get(), "raised": raised}})
}

async fn said(models: &Models, args: &[Value]) -> Value {
    let names: Vec<&str> = items(args.first()).iter().filter_map(Value::as_str).collect();
    let word = |at: usize| args.get(at).and_then(Value::as_str).unwrap_or("");
    let patience = args.get(4).and_then(Value::as_f64).unwrap_or(7.0);
    let enough = args.get(5).and_then(Value::as_u64);
    let mut lines: Vec<Vec<String>> = Vec::new();
    let heard = models
        .said(&names, word(1), word(2), tokens(args.get(3)), patience, |fields| {
            lines.push(fields.iter().map(|field| (*field).to_owned()).collect());
            enough.is_some_and(|enough| u64::try_from(lines.len()).is_ok_and(|n| n >= enough))
        })
        .await;
    match heard {
        Ok(words) => json!({"got": {"text": words, "lines": lines, "raised": null}}),
        Err(failed) => json!({"got": {"text": null, "lines": lines, "raised": raised(&failed)}}),
    }
}

pub(crate) async fn call(state: &State, name: &str, args: &[Value]) -> Value {
    let models = &state.models;
    let word = |at: usize| args.get(at).and_then(Value::as_str).unwrap_or("");
    match name {
        "models.stream" => stream(models, args).await,
        "models.complete" => {
            let effort = args.get(4).and_then(Value::as_str);
            let whole = models.complete(word(0), word(1), word(2), tokens(args.get(3)), effort, &Cancel::new()).await;
            match whole {
                Ok(words) => json!({"got": words}),
                Err(failed) => raised(&failed),
            }
        }
        "models.line_up" => json!({"got": models.line_up(word(0))}),
        "models.together" => {
            let log = Log { clock: models.clock.clone(), entries: Rc::default() };
            play(models.clone(), log.clone(), &json!({"askers": args.first()}), false).await;
            json!({"got": log.told(false)})
        }
        "models.script" => json!({"got": script(args.first().unwrap_or(&Value::Null)).await}),
        "lookup._said" => state.loop_thread.run_until(said(models, args)).await,
        _ => json!({"not_asked": format!("no call {name}")}),
    }
}
