//! The scenes of S13. `tests/scripts/lesson.json` holds them and `lesson.trace.json` what `stage/lesson.py` asked, sent and
//! kept in them, with `director.py`'s screen made up. Written by the judge of the plan (`W3/servers/judge/stage_s11_s13`).

use super::{Director, Hands, Lecture, answered, begin, prepare, saying};
use crate::foresight::course::{BASE, Tape, WALL, differs, models, page, scenes, stage};
use crate::foresight::{Later, raised};
use crate::models::Models;
use crate::state::{Session, Stage};
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::rc::Rc;
use tokio::task::LocalSet;
use velody_logic::director::Object;
use velody_logic::roles::Entry;
use velody_logic::sys;
use velody_serve::{Cancel, Clock, Stop, TaskSet};

/// What `lesson.py` uses of `director.Session`, played on a real session of the stage.
struct Screen {
    tape: Rc<Tape>,
    number: Cell<i64>,
    send_s: f64,
    script: Rc<RefCell<VecDeque<Value>>>,
    /// Who writes: the author, and those who stand in for him.
    authors: Vec<String>,
}

struct Played(Rc<Screen>);

impl Hands for Played {
    fn send(
        &self,
        _stage: &Rc<RefCell<Stage>>,
        _session: &Rc<RefCell<Session>>,
        message: Object,
        of: Option<i64>,
        cancel: Cancel,
    ) -> Later<Result<i64, Stop>> {
        let screen = Rc::clone(&self.0);
        Box::pin(async move {
            if screen.send_s > 0.0 {
                velody_serve::until(&cancel, screen.tape.clock.sleep(screen.send_s)).await?;
            }
            if message["type"] == "moment" {
                screen.number.set(screen.number.get().saturating_add(1));
            }
            if of.is_none_or(|of| of == screen.number.get()) {
                screen.tape.note(vec!["send".into(), Value::Object(message), of.map_or(Value::Null, Value::from)]);
            }
            Ok(screen.number.get())
        })
    }

    fn tell(&self, _stage: &Rc<RefCell<Stage>>, message: Object, cancel: Cancel) -> Later<Result<(), Stop>> {
        let screen = Rc::clone(&self.0);
        Box::pin(async move {
            if screen.send_s > 0.0 {
                velody_serve::until(&cancel, screen.tape.clock.sleep(screen.send_s)).await?;
            }
            screen.tape.note(vec!["tell".into(), Value::Object(message)]);
            Ok(())
        })
    }

    fn leave(&self, stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) {
        self.0.tape.note(vec!["leave".into()]);
        let dropped = {
            let mut session = session.borrow_mut();
            session.lecture.take().filter(|lecture| lecture.borrow().begun && !lecture.borrow().over)
        };
        if let Some(lecture) = dropped {
            let mut message = Map::new();
            message.insert("type".into(), "lesson".into());
            message.insert("id".into(), lecture.borrow().req.clone());
            message.insert("dropped".into(), true.into());
            let told = self.tell(stage, message, Cancel::new());
            session.borrow().tasks.spawn("dropped", |_| told);
        }
    }

    fn record(&self, _stage: &Rc<RefCell<Stage>>, _session: &Rc<RefCell<Session>>, model: &str) {
        self.0.tape.note(vec!["record".into(), "lesson".into(), model.into()]);
    }

    fn models(&self, stage: &Rc<RefCell<Stage>>) -> Models {
        models(stage, &self.0.tape, &self.0.script)
    }

    fn authors(&self, _stage: &Rc<RefCell<Stage>>) -> Result<Vec<Entry>, Stop> {
        let entry = |model: &String| Entry {
            model: model.clone(),
            reasoning_effort: Some("low".into()),
            thinks_with: None,
            finished_thought: None,
            timeout: Some(90.0),
        };
        Ok(self.0.authors.iter().map(entry).collect())
    }
}

fn words(of: &Value) -> String {
    of.as_str().expect("words").to_owned()
}

async fn play(scene: Value) -> Vec<Value> {
    let home = tempfile::tempdir().expect("a folder");
    let clock = Clock::by_hand(BASE, WALL);
    let tape = Tape::new(clock.clone());
    let stage = stage(home.path(), clock.clone());
    let kept = stage.borrow().config.data.join("lessons");
    if let Some(put) = scene["kept"].as_object() {
        fs::create_dir_all(&kept).expect("a folder");
        for (key, content) in put {
            sys::replace_file(&kept.join(format!("{key}.json")), 0o600, content.to_string().as_bytes()).expect("a file");
        }
    }
    let session = stage.borrow_mut().session("fold");
    let (shown, _held) = page(clock.clone()).await;
    {
        let mut session = session.borrow_mut();
        session.pages.push(shown);
        session.rules.hello = scene["screen"].as_object().cloned().expect("a screen");
    }
    let screen = Rc::new(Screen {
        tape: Rc::clone(&tape),
        number: Cell::default(),
        send_s: scene["send_s"].as_f64().unwrap_or_default(),
        script: Rc::new(RefCell::new(scene["model"].as_array().cloned().expect("models").into())),
        authors: scene["authors"].as_array().map_or_else(|| vec!["made-up/author".into()], |all| all.iter().map(words).collect()),
    });
    let singing = TaskSet::new(&Cancel::new(), |_| {});
    let tasks = TaskSet::new(&Cancel::new(), |_| {});
    let mut lectures: Vec<(String, Rc<RefCell<Lecture>>)> = Vec::new();
    for step in scene["steps"].as_array().expect("steps") {
        tape.at(step["at"].as_f64().expect("a time")).await;
        let what = words(&step["do"]);
        let name = step["l"].as_str().unwrap_or_default().to_owned();
        let lecture = lectures.iter().find(|(had, _)| *had == name).map(|(_, lecture)| Rc::clone(lecture));
        match what.as_str() {
            "new" => {
                let hands: Rc<dyn Hands> = Rc::new(Played(Rc::clone(&screen)));
                lectures.push((name, Lecture::with(words(&step["sid"]), step["req"].clone(), hands)));
            }
            "leave" => Played(Rc::clone(&screen)).leave(&stage, &session),
            "moment" => {
                screen.number.set(screen.number.get().saturating_add(1));
                tape.note(vec!["moment".into(), screen.number.get().into()]);
            }
            "hello" => session.borrow_mut().rules.hello = step["screen"].as_object().cloned().expect("a screen"),
            "sing" => {
                let song = step["on"].as_bool().expect("on or off").then(|| {
                    singing.spawn("song", |cancel| async move {
                        cancel.cancelled().await;
                        Ok(())
                    })
                });
                session.borrow_mut().making = song;
            }
            "files" => {
                let mut names: Vec<String> = fs::read_dir(&kept)
                    .map(|folder| folder.filter_map(|file| file.ok()?.file_name().into_string().ok()).collect())
                    .unwrap_or_default();
                names.retain(|name| name.ends_with(".json"));
                names.sort();
                let found: Map<String, Value> = names
                    .into_iter()
                    .map(|name| {
                        let text = fs::read_to_string(kept.join(&name)).expect("a file");
                        (name, serde_json::from_str(&text).expect("JSON"))
                    })
                    .collect();
                tape.note(vec!["files".into(), Value::Object(found)]);
            }
            _ => {
                let lecture = lecture.expect("a lecture");
                let (stage, session, tape, step) = (Rc::clone(&stage), Rc::clone(&session), Rc::clone(&tape), step.clone());
                tasks.spawn("step", |cancel| async move {
                    let ran = match step["do"].as_str().expect("what to do") {
                        "prepare" => {
                            let (facts, after, clock) = (step["facts"].clone(), step["facts_after"].as_f64(), tape.clock.clone());
                            let facts = Box::pin(async move {
                                clock.sleep(after.unwrap_or_default()).await;
                                if facts["fail"].as_bool().unwrap_or_default() {
                                    return Err(raised("OSError"));
                                }
                                Ok(facts.as_object().cloned().expect("facts"))
                            });
                            let request = step["request"].as_object().cloned().expect("a request");
                            prepare(&stage, &session, &lecture, request, words(&step["ask"]), facts, &cancel).await
                        }
                        "begin" => begin(&stage, &session, &lecture, &cancel).await,
                        "saying" => {
                            let message = step["msg"].as_object().cloned().expect("a message");
                            saying(&stage, &session, &lecture, message, &cancel).await
                        }
                        "answered" => {
                            let n = step["n"].as_i64().expect("a number");
                            answered(&stage, &session, &lecture, n, words(&step["words"]), &cancel).await
                        }
                        other => panic!("an unknown step: {other}"),
                    };
                    let how = match ran {
                        Ok(()) => "done",
                        Err(Stop::Cancelled) => return Ok(()),
                        Err(Stop::Failed(_)) => "raised",
                    };
                    tape.note(vec![how.into(), step["do"].clone(), step["l"].clone()]);
                    Ok(())
                });
            }
        }
    }
    tape.at(scene["until"].as_f64().expect("an end")).await;
    tasks.cancel_and_join().await;
    let ended: Map<String, Value> =
        lectures.iter().map(|(name, lecture)| (name.clone(), json!([lecture.borrow().begun, lecture.borrow().over]))).collect();
    let mine = lectures
        .iter()
        .find(|(_, lecture)| session.borrow().lecture.as_ref().is_some_and(|had| Rc::ptr_eq(had, lecture)))
        .map_or(Value::Null, |(name, _)| name.clone().into());
    tape.note(vec!["end".into(), Value::Object(ended), session.borrow().resting.into(), mine]);
    tape.take()
}

#[test]
fn a_lesson_is_given_as_the_python_gives_it() {
    let (scenes, wanted) = scenes("lesson");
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

/// The scenes have authors of their own; this is the list that a real lesson gets.
#[test]
fn a_real_lesson_has_those_who_stand_in_for_its_writer() {
    let home = tempfile::tempdir().expect("a folder");
    let authors = Director.authors(&stage(home.path(), Clock::by_hand(BASE, WALL))).expect("the authors");
    assert!(authors.len() > 1, "nobody stands in for the writer of a lesson");
}

#[test]
fn generated_parts_follow_the_spoken_clip_not_the_step_number() {
    let parts = json!([
        {"id":"axle", "label":"축", "pieces":[["cylinder",0,0,0,0.5,1,0.5,90,0,0]]},
        {"id":"vane", "label":"날개", "motion":"spinZ", "pivot":[0,0,0], "pieces":[["box",0,0,0,4,0.4,0.2,0,0,0]]},
        {"id":"base", "label":"받침", "zoom":1.5, "pieces":[["box",0,-2,0,2,0.2,1,0,0,0]]}
    ]);
    let lesson = json!({"title":"회전 모형", "parts":parts,"steps":[{"say":"{axle|축}을 봐요."},{"say":"날개가 돌아요."},{"say":"받침이 지지해요."}]});
    let scene = json!({"screen":{"w":475,"h":751}, "model":[{"say":lesson},{"say":{"heart":true,"faults":[]}}], "until":1.0, "steps":[
        {"at":0.0,"do":"new","sid":"q1","req":"speaker"},
        {"at":0.1,"do":"prepare","ask":"회전 장치의 구조를 설명해 줘","request":{},"facts":{}},
        {"at":0.2,"do":"hello","screen":{"w":821,"h":1088}},
        {"at":0.3,"do":"begin"},
        {"at":0.4,"do":"saying","msg":{"n":30,"from":0,"to":8,"wait":0.42,"lasts":3.15}},
        {"at":0.5,"do":"saying","msg":{"n":10,"from":0,"to":6,"wait":0.13,"lasts":2.75}},
        {"at":0.6,"do":"saying","msg":{"n":20,"from":0,"to":7,"wait":0.24,"lasts":3.8}},
        {"at":0.7,"do":"saying","msg":{"done":true}}
    ]});
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap();
    let tape = LocalSet::new().block_on(&runtime, play(scene));
    let sent: Vec<_> = tape.iter().filter(|r| r[1] == "send").map(|r| &r[2]).collect();
    assert!(
        sent.iter().any(|m| m["xml"].as_str().is_some_and(|s| s.contains("data-assembly") && s.contains("805px") && s.contains("spinZ")))
    );
    let timing: Vec<_> =
        sent.iter().filter(|m| m["type"] == "saying").map(|m| json!([m["marks"], m["wait"], m["lasts"], m["done"]])).collect();
    assert_eq!(
        timing,
        vec![
            json!([[[0.0, "base"]], 0.42, 3.15, null]),
            json!([[[0.0, "axle"]], 0.13, 2.75, null]),
            json!([[[0.0, "vane"]], 0.24, 3.8, null]),
            json!([null, null, null, true])
        ]
    );
}

#[test]
fn ambiguous_parts_never_acquire_a_spoken_mark() {
    for say in ["축받이가 움직여요.", "고리가 돌아요.", "{b|축}이 돌아요.", "축이 {a|돌아요}."] {
        let piece = json!([["box", 0, 0, 0, 1, 1, 1, 0, 0, 0]]);
        let raw = json!({"parts":[{"id":"a","label":"축","pieces":piece},{"id":"b","label":"축받이","pieces":piece}],
            "steps":[{"say":"{a|축}이에요."},{"say":"{b|축받이}예요."},{"say":say}]});
        assert!(super::Drawn::of(raw.as_object().unwrap().clone(), String::new(), (475, 751)).is_err(), "bad spoken mark accepted: {say}");
    }
}
