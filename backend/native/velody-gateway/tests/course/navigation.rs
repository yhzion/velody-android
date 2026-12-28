//! `navigation.py`: the way he is on, with the searches, the router, the map and the phone played.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use serde_json::{Map, Value, json};
use velody_gateway::around::{Around, Call};
use velody_gateway::deps::Deps;
use velody_gateway::gateway::Core;
use velody_gateway::navigation::Navigator;
use velody_gateway::passed::NavError;
use velody_gateway::phone::{Answer, Button, PhoneRef};
use velody_gateway::spawn::{self, Tasks};
use velody_gateway::speech::Speech;
use velody_gateway::teaching::Teaching;
use velody_logic::lookup::Page;
use velody_logic::navigation::{self as rules, Destination, Route};
use velody_logic::weather::Coordinate;
use velody_out::places::PlacesError;
use velody_serve::{Stop, Turnstile};

use crate::harness::{Rig, judge, number, object, phone, settle, tasks, text};

struct Town {
    rig: Rig,
    core: Rc<Core>,
    scene: Value,
    background: Rc<Tasks>,
    /// The phones of the scene by their names, each with its floor.
    phones: RefCell<HashMap<String, (PhoneRef, Turnstile)>>,
    connected: RefCell<HashMap<String, PhoneRef>>,
    routes: RefCell<VecDeque<Value>>,
}

struct World(Rc<Town>);

/// Not reached by a way.
fn other<T>() -> T {
    panic!("a way has no use for this")
}

fn written(coordinate: Coordinate) -> Value {
    match coordinate {
        Coordinate::Integer(whole) => json!(i64::try_from(whole).unwrap()),
        Coordinate::Float(number) => json!(number),
    }
}

impl World {
    fn named(&self, phone: &PhoneRef) -> (String, Turnstile) {
        let phones = self.0.phones.borrow();
        let (name, (_, floor)) = phones.iter().find(|(_, (one, _))| Rc::ptr_eq(one, phone)).unwrap();
        (name.clone(), floor.clone())
    }

    /// The answer of a search or of the router, after its delay: "lookup" for no such place, "net" for no answer.
    async fn answer(&self, told: Value) -> Result<Value, PlacesError> {
        self.0.rig.clock.sleep(told[0].as_f64().unwrap()).await;
        match told[1].as_str() {
            Some("lookup") => Err(PlacesError::NotFound("no such place".to_owned())),
            Some("net") => Err(PlacesError::Unreadable),
            _ => Ok(told[1].clone()),
        }
    }
}

impl Around for World {
    fn core(&self) -> Rc<Core> {
        Rc::clone(&self.0.core)
    }

    fn background(&self) -> Rc<Tasks> {
        Rc::clone(&self.0.background)
    }

    fn connected(&self, device: &str) -> Option<PhoneRef> {
        self.0.connected.borrow().get(device).cloned()
    }

    fn phone(&self, session: &PhoneRef) -> PhoneRef {
        Rc::clone(session)
    }

    fn floor(&self, session: &PhoneRef) -> Turnstile {
        self.named(session).1
    }

    fn location(&self, _session: &PhoneRef) -> Option<Map<String, Value>> {
        other()
    }

    fn send<'a>(&'a self, session: &'a PhoneRef, payload: String) -> Call<'a, Result<(), Stop>> {
        self.0.rig.note(json!(["send", self.named(session).0, payload]));
        Box::pin(async { Ok(()) })
    }

    fn tell<'a>(&'a self, _session: &'a PhoneRef, _text: &'a str) -> Call<'a, Result<(), Stop>> {
        other()
    }

    fn keep_lesson(&self, _lesson: &Rc<RefCell<Teaching>>) -> Result<(), Stop> {
        other()
    }

    fn offer_lesson<'a>(&'a self, _lesson: &'a Rc<RefCell<Teaching>>, _text: &'a str) -> Call<'a, Result<(), Stop>> {
        other()
    }

    fn hold_haru<'a>(&'a self, _phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>> {
        other()
    }

    fn release_haru<'a>(&'a self, _phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>> {
        other()
    }

    fn report<'a>(&'a self, phone: &'a PhoneRef, words: &'a str, again: bool, passing: bool) -> Call<'a, Result<bool, Stop>> {
        Box::pin(async move {
            self.0.rig.note(json!(["report", self.named(phone).0, words, again, passing]));
            let speaks = self.0.scene.get("speaks").and_then(Value::as_f64).unwrap_or(0.5);
            spawn::wait(self.0.rig.clock.sleep(speaks)).await?;
            Ok(true)
        })
    }

    fn ask<'a>(
        &'a self,
        _phone: &'a PhoneRef,
        _text: &'a str,
        _buttons: Vec<Button>,
        _ttl_s: f64,
    ) -> Call<'a, Result<Option<Answer>, Stop>> {
        other()
    }

    fn end_question<'a>(&'a self, _phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>> {
        other()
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
        other()
    }

    fn stage_teach(
        &self,
        _device: &str,
        _ask: &str,
        _wait: &str,
        _location: Option<Map<String, Value>>,
        _kept: &str,
        _before: &str,
    ) -> String {
        other()
    }

    fn stage_begin(&self, _moment: &str) {
        other()
    }

    fn stage_saying(&self, _moment: &str, _n: i64, _first: usize, _last: usize, _wait: f64, _lasts: f64) {
        other()
    }

    fn stage_said(&self, _moment: &str) {
        other()
    }

    fn stage_answered(&self, _moment: &str, _n: i64, _words: &str) {
        other()
    }

    fn stage_speech(&self, _device: &str, _to: &str, _occasion: &str) -> String {
        other()
    }

    fn stage_thought(&self, _moment: &str, _text: &str) {
        other()
    }

    fn stage_navigation(&self, device: &str, message: &Map<String, Value>) {
        self.0.rig.note(json!(["stage.navigation", device, message]));
    }

    fn destination<'a>(&'a self, to: &'a str, nearest: bool, here: (Coordinate, Coordinate)) -> Call<'a, Result<Destination, PlacesError>> {
        self.0.rig.note(json!(["destination", to, nearest, [written(here.0), written(here.1)]]));
        let told = self.0.scene["places"][to].clone();
        Box::pin(async move {
            let found = self.answer(told).await?;
            Ok(Destination { name: found["name"].clone(), lat: found["lat"].clone(), lon: found["lon"].clone() })
        })
    }

    fn route(&self, start: (Coordinate, Coordinate), end: (Coordinate, Coordinate), walk: bool) -> Call<'_, Result<Route, PlacesError>> {
        let start = [written(start.0), written(start.1)];
        let end = [written(end.0), written(end.1)];
        self.0.rig.note(json!(["route", start, end, walk]));
        let told = self.0.routes.borrow_mut().pop_front().unwrap();
        Box::pin(async move {
            let found = self.answer(told).await?;
            Ok(rules::parse_route(&found).unwrap())
        })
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
    let core = rig.core(Deps::default());
    let town = Rc::new(Town {
        rig: rig.clone(),
        core: Rc::clone(&core),
        background: tasks(),
        phones: RefCell::default(),
        connected: RefCell::default(),
        routes: RefCell::new(scene["routes"].as_array().cloned().unwrap_or_default().into()),
        scene: scene.clone(),
    });
    let mut lines = Vec::new();
    let devices = object(&scene["devices"]);
    for (name, device) in &devices {
        let (one, line) = phone(&core, name).await;
        one.borrow_mut().device = device.as_str().unwrap().to_owned();
        lines.push(line);
        town.phones.borrow_mut().insert(name.clone(), (one, Turnstile::default()));
    }
    let around: Rc<dyn Around> = Rc::new(World(Rc::clone(&town)));
    let navigator = Navigator::new();
    let running = tasks();
    for step in scene["steps"].as_array().unwrap() {
        rig.at(number(step, "at")).await;
        let session = step.get("phone").map(|name| Rc::clone(&town.phones.borrow()[name.as_str().unwrap()].0));
        let device = text(step, "device");
        match text(step, "do") {
            "connect" => {
                let session = session.unwrap();
                let device = session.borrow().device.clone();
                town.connected.borrow_mut().insert(device, session);
            }
            "located" => session.unwrap().borrow_mut().location = step["location"].as_object().cloned(),
            "in_car" => session.unwrap().borrow_mut().in_car = step["value"] == true,
            "close" => session.unwrap().borrow_mut().closed = true,
            "start" => {
                let session = session.unwrap();
                let (navigator, around, rig, step) = (Rc::clone(&navigator), Rc::clone(&around), rig.clone(), step.clone());
                running.spawn("step", |_| async move {
                    let to = text(&step, "to");
                    let nearest = step["nearest"] == true;
                    match navigator.start(&around, &session, to, nearest, text(&step, "mode")).await {
                        Ok(said) => rig.note(json!(["start", to, said])),
                        Err(NavError::NoWay(why)) => rig.note(json!(["start", to, "NoWay", why])),
                        Err(NavError::Stop(_)) => rig.note(json!(["start", to, "cancelled"])),
                    }
                    Ok(())
                });
            }
            "position" => navigator.position(&around, &session.unwrap(), &object(&step["data"])),
            "set_mode" => navigator.set_mode(&around, device, text(step, "mode")),
            "stop" => {
                let stopped = navigator.stop(&around, device);
                rig.note(json!(["stop", stopped]));
            }
            "about" => rig.note(json!(["about", navigator.about(device)])),
            "hello" => {
                let session = session.unwrap();
                navigator.phone_arrived(&around, &session, &object(&step["hello"]));
                let can_follow = session.borrow().context.borrow().navigation.can_follow;
                rig.note(json!(["can_follow", can_follow]));
            }
            "stage_is_back" => navigator.stage_is_back(&around),
            "speaks" => {
                let floor = around.floor(&session.unwrap());
                let (rig, seconds) = (rig.clone(), number(step, "for"));
                running.spawn("step", |_| async move {
                    let _turn = spawn::wait(floor.enter()).await?;
                    spawn::wait(rig.clock.sleep(seconds)).await?;
                    Ok(())
                });
            }
            other => panic!("no step {other}"),
        }
    }
    rig.at(number(&scene, "until")).await;
    running.cancel();
    town.background.cancel();
    settle().await;
    rig.entries.take()
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn ways_are_gone_as_the_python_guides_them() {
    judge("navigation", scene, |_| Vec::new()).await;
}
