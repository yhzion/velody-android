//! `teaching.py`: a lesson, with the stage, her voice, his answers and his buttons played.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use serde_json::{Map, Value, json};
use velody_gateway::around::{Around, Call};
use velody_gateway::deps::{Deps, Synthesize};
use velody_gateway::gateway::Core;
use velody_gateway::phone::{Answer, Button, PhoneRef, Question};
use velody_gateway::promise::Promise;
use velody_gateway::spawn::{self, Tasks};
use velody_gateway::speech::Speech;
use velody_gateway::teaching::{self, Teaching};
use velody_logic::lookup::Page;
use velody_logic::navigation::{Destination, Route};
use velody_logic::weather::Coordinate;
use velody_out::places::PlacesError;
use velody_serve::{Stop, Turnstile};

use crate::harness::{Rig, judge, number, object, phone, settle, tasks, text};
use crate::speech::voice;

struct Room {
    rig: Rig,
    core: Rc<Core>,
    scene: Value,
    background: Rc<Tasks>,
    phone: PhoneRef,
    floor: Turnstile,
    synthesize: Synthesize,
    connected: Cell<bool>,
    /// His question has been taken from the screen by something else.
    gone: Cell<bool>,
    answers: RefCell<VecDeque<Value>>,
}

struct World(Rc<Room>);

/// Not reached by a lesson.
fn other<T>() -> T {
    panic!("a lesson has no use for this")
}

fn question() -> Rc<Question> {
    Rc::new(Question {
        id: "q".to_owned(),
        text: String::new(),
        buttons: Vec::new(),
        answered: Promise::default(),
        posted_at: 0.0,
        by_word: false,
    })
}

/// `round(number, 4)`
fn four(number: f64) -> f64 {
    (number * 10_000.0).round() / 10_000.0
}

impl World {
    fn note(&self, what: Value) {
        self.0.rig.note(what);
    }

    fn done(&self) -> Call<'_, Result<(), Stop>> {
        Box::pin(async { Ok(()) })
    }

    async fn sleep(&self, seconds: f64) -> Result<(), Stop> {
        spawn::wait(self.0.rig.clock.sleep(seconds)).await?;
        Ok(())
    }
}

impl Around for World {
    fn core(&self) -> Rc<Core> {
        Rc::clone(&self.0.core)
    }

    fn background(&self) -> Rc<Tasks> {
        Rc::clone(&self.0.background)
    }

    fn connected(&self, _device: &str) -> Option<PhoneRef> {
        other()
    }

    fn phone(&self, session: &PhoneRef) -> PhoneRef {
        Rc::clone(session)
    }

    fn floor(&self, _session: &PhoneRef) -> Turnstile {
        self.0.floor.clone()
    }

    fn location(&self, _session: &PhoneRef) -> Option<Map<String, Value>> {
        self.0.scene["location"].as_object().cloned()
    }

    fn send<'a>(&'a self, _session: &'a PhoneRef, _payload: String) -> Call<'a, Result<(), Stop>> {
        other()
    }

    fn tell<'a>(&'a self, _session: &'a PhoneRef, text: &'a str) -> Call<'a, Result<(), Stop>> {
        self.note(json!(["tell", text]));
        self.done()
    }

    fn keep_lesson(&self, lesson: &Rc<RefCell<Teaching>>) -> Result<(), Stop> {
        let lesson = lesson.borrow();
        self.note(json!(["keep_lesson", lesson.key, lesson.title, lesson.ask]));
        Ok(())
    }

    fn offer_lesson<'a>(&'a self, _lesson: &'a Rc<RefCell<Teaching>>, text: &'a str) -> Call<'a, Result<(), Stop>> {
        self.note(json!(["offer_lesson", text]));
        self.done()
    }

    fn hold_haru<'a>(&'a self, phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>> {
        self.note(json!(["hold_haru", phone.borrow().busy_actions]));
        self.done()
    }

    fn release_haru<'a>(&'a self, phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>> {
        self.note(json!(["release_haru", phone.borrow().busy_actions]));
        self.done()
    }

    fn report<'a>(&'a self, phone: &'a PhoneRef, words: &'a str, again: bool, passing: bool) -> Call<'a, Result<bool, Stop>> {
        Box::pin(async move {
            self.note(json!(["report", words, again, passing]));
            let on_clip = phone.borrow().on_clip.clone();
            let Some(on_clip) = on_clip else {
                self.sleep(1.0).await?;
                words.clone_into(&mut phone.borrow_mut().said);
                return Ok(true);
            };
            phone.borrow_mut().cut = false;
            let heard = self.0.scene["heard"].get(words).and_then(Value::as_str).unwrap_or(words);
            let mut wait = 0.0;
            for piece in self.0.core.phrases.breaths(words) {
                let sound = spawn::wait((self.0.synthesize)(piece.clone())).await??;
                on_clip(&piece, &sound, wait);
                wait += 0.5;
            }
            for _ in 0..10 {
                self.sleep(0.1).await?;
                if phone.borrow().cut {
                    phone.borrow_mut().said.clear();
                    return Ok(false);
                }
            }
            heard.clone_into(&mut phone.borrow_mut().said);
            Ok(true)
        })
    }

    fn ask<'a>(&'a self, phone: &'a PhoneRef, text: &'a str, buttons: Vec<Button>, ttl_s: f64) -> Call<'a, Result<Option<Answer>, Stop>> {
        Box::pin(async move {
            let buttons: Vec<Value> = buttons.iter().map(|button| json!({"label": button.label, "answer": button.answer})).collect();
            self.note(json!(["ask", text, buttons, ttl_s]));
            let told = self.0.answers.borrow_mut().pop_front().unwrap();
            let tenths = (told[0].as_f64().unwrap() * 10.0).round();
            let mut waited = 0.0;
            while waited < tenths {
                self.sleep(0.1).await?;
                waited += 1.0;
                if self.0.gone.replace(false) {
                    phone.borrow_mut().question = None;
                    return Ok(None);
                }
            }
            Ok(told[1].as_str().map(|words| Answer { words: words.to_owned(), pressed: None }))
        })
    }

    fn end_question<'a>(&'a self, phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>> {
        self.note(json!(["end_question"]));
        phone.borrow_mut().question = None;
        self.done()
    }

    fn address<'a>(&'a self, _phone: &'a PhoneRef, _speech: &'a Rc<Speech>) -> Call<'a, Result<(), Stop>> {
        other()
    }

    fn send_json<'a>(&'a self, _phone: &'a PhoneRef, _payload: String) -> Call<'a, Result<bool, Stop>> {
        other()
    }

    fn play_frame<'a>(&'a self, _phone: &'a PhoneRef, _audio: &'a [f32]) -> Call<'a, Result<bool, Stop>> {
        other()
    }

    fn stage_connected(&self) -> bool {
        self.0.connected.get()
    }

    fn stage_teach(&self, device: &str, ask: &str, wait: &str, location: Option<Map<String, Value>>, kept: &str, before: &str) -> String {
        self.note(json!(["stage.teach", device, ask, wait, location, kept, before]));
        "m1".to_owned()
    }

    fn stage_begin(&self, moment: &str) {
        self.note(json!(["stage.begin", moment]));
    }

    fn stage_saying(&self, moment: &str, n: i64, first: usize, last: usize, wait: f64, lasts: f64) {
        self.note(json!(["stage.saying", moment, n, first, last, four(wait), four(lasts)]));
    }

    fn stage_said(&self, moment: &str) {
        self.note(json!(["stage.said", moment]));
    }

    fn stage_answered(&self, moment: &str, n: i64, words: &str) {
        self.note(json!(["stage.answered", moment, n, words]));
    }

    fn stage_speech(&self, _device: &str, _to: &str, _occasion: &str) -> String {
        other()
    }

    fn stage_thought(&self, _moment: &str, _text: &str) {
        other()
    }

    fn stage_navigation(&self, _device: &str, _message: &Map<String, Value>) {
        other()
    }

    fn destination<'a>(
        &'a self,
        _to: &'a str,
        _nearest: bool,
        _here: (Coordinate, Coordinate),
    ) -> Call<'a, Result<Destination, PlacesError>> {
        other()
    }

    fn route(&self, _start: (Coordinate, Coordinate), _end: (Coordinate, Coordinate), _walk: bool) -> Call<'_, Result<Route, PlacesError>> {
        other()
    }

    fn sources<'a>(&'a self, _queries: &'a [String], _names: &'a [String]) -> Call<'a, Result<Vec<Page>, String>> {
        other()
    }

    fn write<'a>(&'a self, _messages: &'a [Value], _on: Box<dyn FnMut(&str) + 'a>) -> Call<'a, Result<(), String>> {
        other()
    }

    fn check<'a>(&'a self, _messages: &'a [Value], _within: f64) -> Call<'a, Result<String, String>> {
        other()
    }
}

async fn scene(scene: Value) -> Vec<Value> {
    let rig = Rig::new();
    let synthesize = voice(&rig, &scene);
    let core = rig.core(Deps { synthesize: Some(Rc::clone(&synthesize)), ..Deps::default() });
    let (phone, _line) = phone(&core, "p1").await;
    phone.borrow_mut().device = "d1".to_owned();
    let room = Rc::new(Room {
        rig: rig.clone(),
        core,
        background: tasks(),
        phone: Rc::clone(&phone),
        floor: Turnstile::default(),
        synthesize,
        connected: Cell::new(true),
        gone: Cell::new(false),
        answers: RefCell::new(scene["answers"].as_array().cloned().unwrap_or_default().into()),
        scene: scene.clone(),
    });
    let running = tasks();
    let mut lesson: Option<Rc<RefCell<Teaching>>> = None;
    for step in scene["steps"].as_array().unwrap() {
        rig.at(number(step, "at")).await;
        match text(step, "do") {
            "new" => lesson = Some(Teaching::around(Rc::new(World(Rc::clone(&room))), &room.phone)),
            name @ ("run" | "begin") => {
                let lesson = Rc::clone(lesson.as_ref().unwrap());
                let (rig, name, step) = (rig.clone(), name.to_owned(), step.clone());
                running.spawn("step", |_| async move {
                    let outcome = if name == "run" {
                        teaching::run(&lesson, text(&step, "ask"), text(&step, "wait"), text(&step, "before")).await
                    } else {
                        teaching::begin(&lesson).await
                    };
                    match outcome {
                        Ok(()) => rig.note(json!([name, null])),
                        Err(Stop::Cancelled) => rig.note(json!([name, "cancelled"])),
                        Err(Stop::Failed(why)) => panic!("{why}"),
                    }
                    Ok(())
                });
            }
            "hears" => teaching::hears(lesson.as_ref().unwrap(), &object(&step["message"])),
            "words" => {
                let context = Rc::clone(&phone.borrow().context);
                let mut context = context.borrow_mut();
                context.words = step["words"].as_u64().unwrap();
                context.words_at = rig.clock.mono();
            }
            "connected" => room.connected.set(step["value"] == true),
            "question" => {
                if step["value"] == "gone" {
                    room.gone.set(true);
                } else {
                    phone.borrow_mut().question = Some(question());
                }
            }
            "close" => phone.borrow_mut().closed = true,
            "state" => {
                let (preparing, title, key) = {
                    let lesson = lesson.as_ref().unwrap().borrow();
                    (lesson.preparing, lesson.title.clone(), lesson.key.clone())
                };
                rig.note(json!(["state", preparing, title, key, phone.borrow().busy_actions]));
            }
            other => panic!("no step {other}"),
        }
    }
    rig.at(number(&scene, "until")).await;
    running.cancel();
    room.background.cancel();
    settle().await;
    rig.note(json!(["end", phone.borrow().busy_actions]));
    rig.entries.take()
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn lessons_go_as_the_python_gives_them() {
    judge("teaching", scene, |_| Vec::new()).await;
}
