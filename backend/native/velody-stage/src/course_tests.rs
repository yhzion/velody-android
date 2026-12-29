//! The course of answers, against what `streams.py` did: every script of `tests/scripts/streams` (or of `VELODY_STAGE_SCRIPTS`) is
//! played on a clock moved by hand, with made-up model streams and a made-up painter, and what is asked, painted, shown and
//! left must be what stands in the script's `.trace.json`, which the real Python wrote (the S judge of S4 and S5).

use crate::answer::Answer;
use crate::between::NewAnswer;
use crate::config::Config;
use crate::models::Line;
use crate::state::Stage;
use crate::streams::{Paint, subscribe};
use crate::{hands, streams, table};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::future;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::oneshot;
use velody_logic::cues::{self, Box as Place};
use velody_logic::prompts::NAMER;
use velody_logic::streams::Room;
use velody_logic::sys;
use velody_out::net::{OutError, StreamEvent};
use velody_serve::{Cancel, Clock};

const BASE: f64 = 1000.0;
const WALL: f64 = 1_830_000_000.0;
/// Times of the two clocks may differ by what tokio rounds to its milliseconds.
const CLOSE: f64 = 0.05;

pub(crate) type Log = Rc<RefCell<Vec<Value>>>;

fn text<'a>(value: &'a Value, name: &str) -> io::Result<&'a str> {
    value.get(name).and_then(Value::as_str).ok_or_else(|| io::Error::other(format!("no text {name}")))
}

fn number(value: &Value, name: &str) -> io::Result<f64> {
    value.get(name).and_then(Value::as_f64).ok_or_else(|| io::Error::other(format!("no number {name}")))
}

fn flag(value: &Value, name: &str) -> bool {
    value.get(name).and_then(Value::as_bool).unwrap_or(false)
}

fn object(value: &Value, name: &str) -> Map<String, Value> {
    value.get(name).and_then(Value::as_object).cloned().unwrap_or_default()
}

fn list(value: &Value, name: &str) -> Vec<Value> {
    value.get(name).and_then(Value::as_array).cloned().unwrap_or_default()
}

fn at(clock: &Clock) -> Value {
    json!(((clock.mono() - BASE) * 1000.0).round() / 1000.0)
}

/// Which hand a request is of, by what only its prompt says.
fn kind_of(system: &str, user: &str) -> String {
    let named = |marker: &str| {
        let after = user.split_once(marker)?.1;
        after.split_once('"').map(|(name, _)| name.to_owned())
    };
    if system == NAMER {
        "more".to_owned()
    } else if user.contains("Meanwhile you settle how the screen will answer") {
        "light".to_owned()
    } else if user.contains("Name how the screen will answer, two cues") {
        "names".to_owned()
    } else if let Some(name) = named("draw one part: \"") {
        format!("hand:{name}")
    } else if let Some(name) = named("Your part is \"") {
        format!("richer:{name}")
    } else if user.contains("only the cues that have to change") {
        "again".to_owned()
    } else {
        "open".to_owned()
    }
}

/// `stream_model` as the script says it goes.
pub(crate) fn made_up(script: &Value, clock: Clock, asks: Log) -> io::Result<Line> {
    let models = script.get("models").cloned().ok_or_else(|| io::Error::other("no models"))?;
    let date = Regex::new(r"It is [A-Z][a-z]+ \d\d [A-Z][a-z]+ \d{4}, \d\d:\d\d").map_err(io::Error::other)?;
    let counts = RefCell::new(HashMap::<(String, String), usize>::new());
    Ok(Rc::new(move |request, stop: Cancel, mut heard: std::boxed::Box<dyn FnMut(StreamEvent)>| {
        let part =
            |at: usize| request.messages.get(at).and_then(|message| message.get("content")).and_then(Value::as_str).unwrap_or_default();
        let (system, user) = (part(0), part(1));
        let kind = kind_of(system, user);
        asks.borrow_mut().push(json!([
            at(&clock),
            kind,
            request.model,
            system,
            date.replace(user, "It is NOW"),
            request.max_tokens,
            request.hurried
        ]));
        let of_model = models.get(format!("{kind}@{}", request.model));
        let attempts = of_model.or_else(|| models.get(&kind)).or_else(|| models.get("*")).and_then(Value::as_array);
        let mut counts = counts.borrow_mut();
        // counted for each model: which of two calls made at one instant goes out first is left to chance
        let n = *counts.entry((kind, request.model.clone())).and_modify(|n| *n = n.saturating_add(1)).or_insert(0);
        let steps = attempts
            .and_then(|attempts| attempts.get(n.min(attempts.len().saturating_sub(1))))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let clock = clock.clone();
        // two calls of one script must not speak at the very same instant: nobody could say which is heard
        let letters: u32 = request.model.chars().map(u32::from).sum();
        let apart = 0.007 * f64::from(u32::try_from(n).unwrap_or(u32::MAX)) + 0.001 * f64::from(letters % 5);
        std::boxed::Box::pin(async move {
            for (at, step) in steps.into_iter().enumerate() {
                let (dt, what) = (step.get(0).and_then(Value::as_f64).unwrap_or(0.0), step.get(1).and_then(Value::as_str));
                clock.sleep(if at == 0 { dt + apart } else { dt }).await;
                match what {
                    Some("taken") => heard(StreamEvent::Taken),
                    Some("refused") => {
                        let status = step.get(2).and_then(Value::as_u64).and_then(|status| u16::try_from(status).ok()).unwrap_or(500);
                        let retry_after = step.get(3).and_then(Value::as_f64);
                        return Err(OutError::ModelRefused { status, body: "no".to_owned(), retry_after });
                    }
                    _ if stop.is_cancelled() => return Ok(()),
                    Some("text") => heard(StreamEvent::Delta(step.get(2).and_then(Value::as_str).unwrap_or_default().to_owned())),
                    Some("end") => return Ok(()),
                    Some("cut") => return Err(OutError::CutShort("cut".to_owned())),
                    Some("declined") => return Err(OutError::Declined("declined".to_owned())),
                    _ => return Err(OutError::Decode("a step of the script that is none".to_owned())),
                }
            }
            future::pending().await
        })
    }))
}

pub(crate) fn painter(clock: Clock, paints: Log) -> Paint {
    Rc::new(move |cue, paint, change| {
        paints.borrow_mut().push(json!([at(&clock), cue, paint, change]));
        Ok(if paint && cue.contains("data-picture=\"") {
            cue.replace("data-picture=\"", "data-material=\"p.png\" data-was=\"")
        } else if !change && cue.contains("data-edit") {
            cue.replace("data-edit", "data-left")
        } else {
            cue.to_owned()
        })
    })
}

/// Subscribes and writes down everything that comes, with its time.
fn follow(answer: &Rc<RefCell<Answer>>, replay: bool, clock: Clock) -> Log {
    let queue = subscribe(answer, replay);
    let log = Log::default();
    let into = Rc::clone(&log);
    drop(sys::local(async move {
        loop {
            let cue = queue.get().await;
            into.borrow_mut().push(json!([at(&clock), cue.as_deref()]));
        }
    }));
    log
}

struct Scene {
    stage: Rc<RefCell<Stage>>,
    answer: Rc<RefCell<Answer>>,
    facts: Option<oneshot::Sender<Option<Value>>>,
}

fn setting(home: &Path, script: &Value, clock: &Clock, asks: &Log, paints: &Log) -> io::Result<Scene> {
    let mut config = Config::at(home)?;
    config.models_file = home.join("models.json");
    sys::replace_file(&config.models_file, 0o600, &serde_json::to_vec(&json!({"fast": text(script, "fast")?}))?)?;
    let mut stage = Stage::new(Arc::new(config), clock.clone());
    stage.streams.line = Some(made_up(script, clock.clone(), Rc::clone(asks))?);
    stage.streams.paint = Some(painter(clock.clone(), Rc::clone(paints)));
    let fonts: BTreeMap<String, String> =
        object(script, "fonts").into_iter().filter_map(|(name, kind)| Some((name, kind.as_str()?.to_owned()))).collect();
    drop(stage.streams.system.set("SYSTEM".into()));
    drop(stage.streams.fonts.set(Rc::new(fonts)));
    let stage = Rc::new(RefCell::new(stage));

    let said = script.get("answer").ok_or_else(|| io::Error::other("no answer"))?;
    let (facts, waiting) = if flag(said, "waits") {
        let (tell, told) = oneshot::channel();
        (Some(tell), Some(told))
    } else {
        (None, None)
    };
    let before =
        said.get("before").and_then(Value::as_array).map(|all| all.iter().filter_map(|one| Some(one.as_str()?.to_owned())).collect());
    let new = NewAnswer {
        id: "q1".to_owned(),
        model: text(said, "model")?.to_owned(),
        ask: text(said, "ask")?.to_owned(),
        data: object(said, "data"),
        hello: object(said, "hello"),
        situation: text(said, "situation")?.to_owned(),
        before,
        facts: waiting,
        choices: list(said, "choices"),
        optional: flag(said, "optional"),
        past: text(said, "past")?.to_owned(),
        rank: said.get("rank").and_then(Value::as_i64).unwrap_or(0),
    };
    let answer = streams::new_answer(&stage, new).map_err(|why| io::Error::other(format!("{why:?}")))?;
    {
        let mut answer = answer.borrow_mut();
        answer.rules.kid = flag(said, "kid");
        if let Some(Value::Array(room)) = said.get("room") {
            let side = |at: usize| room.get(at).and_then(Value::as_f64).unwrap_or_default();
            answer.rules.room = Room(Place(side(0), side(1), side(2), side(3)));
        }
        answer.private = flag(said, "private");
        answer.pop = flag(said, "pop").then_some(table::Popup { laid: None });
        if let Some(scene) = said.get("host").and_then(Value::as_str) {
            let mut host = Answer::default();
            scene.clone_into(&mut host.rules.scene);
            answer.host = Some(Rc::new(RefCell::new(host)));
        }
    }
    Ok(Scene { stage, answer, facts })
}

/// What is left of the answer.
fn left(answer: &Rc<RefCell<Answer>>) -> Value {
    let answer = answer.borrow();
    let rules = &answer.rules;
    let pairs = |all: &[(String, String)]| all.iter().map(|(a, b)| json!([a, b])).collect::<Vec<_>>();
    json!({
        "running": rules.running,
        "done": *answer.out.done.borrow(),
        "error": answer.out.error.is_some(),
        "now": rules.now.0.iter().map(|(id, cue)| json!([id, cue])).collect::<Vec<_>>(),
        "taken": rules.taken.0.iter().map(|(name, place)| json!([name, cues::spot(*place)])).collect::<Vec<_>>(),
        "hands": rules.hands.0.iter().map(|(name, (place, brief))| json!([name, place, brief])).collect::<Vec<_>>(),
        "nexts": rules.nexts,
        "served": answer.served,
        "refined": rules.refined,
        "changes": rules.changes,
        "exact": rules.exact,
        "idea": rules.idea,
        "opened": rules.opened,
        "enough": rules.enough,
        "told": answer.told.is_cancelled(),
        "lit": answer.lit.is_cancelled(),
        "worded": answer.worded.is_cancelled(),
        "great": rules.great.as_str(),
        "thing": rules.thing.as_ref().and_then(|thing| thing.0.get("key")),
        "up": rules.up.iter().map(|material| material.0.get("key")).collect::<Vec<_>>(),
        "ground": rules.ground.as_ref().and_then(|ground| ground.0.get("key")),
        "scene": rules.scene,
        "named": pairs(&rules.named.0),
        "chart": rules.chart.is_some(),
        "first_cue": rules.stream.first_cue.map(|after| (after * 1000.0).round() / 1000.0),
        "rank": rules.stream.rank,
        "data": rules.data,
        "cues": rules.stream.cues,
        "in_3d": rules.in_3d,
        "children": answer.children.len(),
    })
}

async fn play(home: PathBuf, script: Value) -> io::Result<Value> {
    let clock = Clock::by_hand(BASE, WALL);
    let (asks, paints, acts) = (Log::default(), Log::default(), Log::default());
    let Scene { stage, answer, mut facts } = setting(&home, &script, &clock, &asks, &paints)?;
    let mut subs = vec![("first".to_owned(), follow(&answer, false, clock.clone()))];
    let mut run: Option<Cancel> = None;
    for (n, act) in list(&script, "do").iter().enumerate() {
        clock.sleep_until(BASE + number(act, "at")?).await;
        let what = text(act, "what")?.to_owned();
        let raised = match what.as_str() {
            "run" => {
                let cancel = Cancel::new();
                run = Some(cancel.clone());
                let (stage, answer, acts, clock) = (Rc::clone(&stage), Rc::clone(&answer), Rc::clone(&acts), clock.clone());
                drop(sys::local(async move {
                    // a task that is cancelled before its first step never runs
                    let ended = if cancel.is_cancelled() {
                        "cancelled"
                    } else {
                        match streams::run(&stage, &answer, &cancel).await {
                            Ok(()) => "done",
                            Err(_) => "cancelled",
                        }
                    };
                    acts.borrow_mut().push(json!([at(&clock), "run", ended]));
                }));
                false
            }
            "stop" => {
                answer.borrow().out.stop.cancel();
                false
            }
            "cancel" => {
                if let Some(run) = &run {
                    run.cancel();
                }
                false
            }
            "lit" => {
                if let Some(host) = &answer.borrow().host {
                    host.borrow().lit.cancel();
                }
                false
            }
            "facts" => {
                if let Some(tell) = facts.take() {
                    // nobody may be waiting any more
                    drop(tell.send(act.get("found").filter(|found| !found.is_null()).cloned()));
                }
                false
            }
            "late" => {
                subs.push((format!("late{n}"), follow(&answer, true, clock.clone())));
                false
            }
            "wanted" => {
                hands::wanted(&stage, &answer);
                false
            }
            "see" => hands::see(&stage, &answer, act.get("materials").cloned().unwrap_or_default()).is_err(),
            "change" | "add" => {
                if let Some(data) = answer.borrow_mut().rules.data.as_object_mut() {
                    data.extend(object(act, "data"));
                }
                if what == "add" {
                    hands::add(&stage, &answer).is_err()
                } else {
                    hands::change(&answer, text(act, "why")?);
                    false
                }
            }
            other => return Err(io::Error::other(format!("no act {other}"))),
        };
        if raised {
            acts.borrow_mut().push(json!([at(&clock), what, "raises"]));
        }
    }
    clock.sleep_until(BASE + number(&script, "until")?).await;
    let subs: Map<String, Value> = subs.into_iter().map(|(name, log)| (name, Value::Array(log.borrow().clone()))).collect();
    let end = left(&answer);
    Ok(json!({"asks": asks.take(), "paints": paints.take(), "subs": subs, "acts": acts.take(), "end": end}))
}

/// The first place where the two differ; numbers are times or counts.
pub(crate) fn differs(python: &Value, rust: &Value, path: &str) -> Option<String> {
    match (python, rust) {
        (Value::Number(a), Value::Number(b)) => {
            let near = a.as_f64().zip(b.as_f64()).is_some_and(|(a, b)| (a - b).abs() < CLOSE);
            (!near).then(|| format!("{path}: python {a} | rust {b}"))
        }
        (Value::Array(a), Value::Array(b)) => {
            let inner = a.iter().zip(b).enumerate().find_map(|(n, (a, b))| differs(a, b, &format!("{path}[{n}]")));
            inner.or_else(|| {
                (a.len() != b.len()).then(|| {
                    let n = a.len().min(b.len());
                    format!("{path}: python has {} | rust has {}; first more: {:?} | {:?}", a.len(), b.len(), a.get(n), b.get(n))
                })
            })
        }
        (Value::Object(a), Value::Object(b)) => {
            let inner = a.iter().find_map(|(name, a)| differs(a, b.get(name).unwrap_or(&Value::Null), &format!("{path}.{name}")));
            inner.or_else(|| b.keys().find(|name| !a.contains_key(*name)).map(|name| format!("{path}.{name}: only rust has it")))
        }
        _ => (python != rust).then(|| format!("{path}: python {python} | rust {rust}")),
    }
}

fn instant(entry: &Value) -> i64 {
    let at = entry.get(0).and_then(Value::as_f64).unwrap_or(0.0);
    format!("{at:.1}").replace('.', "").parse().unwrap_or(0)
}

fn by_instant(entries: Option<&mut Value>) {
    if let Some(Value::Array(all)) = entries {
        all.sort_by_cached_key(|entry| {
            (instant(entry), entry.as_array().map(|parts| Value::from(parts.get(1..).unwrap_or_default().to_vec()).to_string()))
        });
    }
}

/// Requests made at one instant have no order: tasks that wake together run in either.
pub(crate) fn settled(trace: &mut Value) {
    for name in ["asks", "paints"] {
        by_instant(trace.get_mut(name));
    }
}

#[test]
fn an_answer_takes_the_course_of_streams_py() -> io::Result<()> {
    let random = sys::env_var("VELODY_STAGE_SCRIPTS").ok();
    let folder = random.as_ref().map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/streams"), PathBuf::from);
    let mut scripts: Vec<PathBuf> = fs::read_dir(&folder)?.map(|entry| entry.map(|entry| entry.path())).collect::<io::Result<_>>()?;
    scripts.retain(|path| path.to_str().is_some_and(|path| path.ends_with(".json") && !path.ends_with(".trace.json")));
    scripts.sort();
    assert!(!scripts.is_empty(), "no scripts in {}", folder.display());
    let home = tempfile::tempdir()?;
    let mut wrong = Vec::new();
    for path in &scripts {
        let script: Value = serde_json::from_slice(&fs::read(path)?)?;
        let mut python: Value = serde_json::from_slice(&fs::read(path.with_extension("trace.json"))?)?;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build()?;
        let mut rust = tokio::task::LocalSet::new().block_on(&runtime, play(home.path().to_owned(), script))?;
        settled(&mut python);
        settled(&mut rust);
        if let Some(why) = differs(&python, &rust, "") {
            let name = path.file_stem().and_then(|name| name.to_str()).unwrap_or_default();
            if random.is_some() {
                sys::replace_file(&path.with_extension("rust"), 0o600, &serde_json::to_vec(&rust)?)?;
            }
            wrong.push(format!("{name}: {}", why.chars().take(900).collect::<String>()));
        }
    }
    sys::report(format_args!("course: {} scenes, {} differ", scripts.len(), wrong.len()));
    // of random scenes `ties.py` says which differ only by an order of one instant that nobody promises
    assert!(
        random.is_some() || wrong.is_empty(),
        "{} scenes differ\n{}",
        wrong.len(),
        wrong.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
    );
    Ok(())
}
