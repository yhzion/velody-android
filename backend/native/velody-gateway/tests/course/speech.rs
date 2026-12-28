//! `speech.py`: she speaks to people, with the web, the writer, the judge of facts and her voice played.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use serde_json::{Map, Value, json};
use velody_gateway::around::{Around, Call};
use velody_gateway::deps::{Deps, Synthesize};
use velody_gateway::gateway::Core;
use velody_gateway::phone::{Answer, Button, PhoneRef};
use velody_gateway::spawn::Tasks;
use velody_gateway::speech::{Audience, Guests, Speech};
use velody_gateway::teaching::Teaching;
use velody_logic::lookup::Page;
use velody_logic::navigation::{Destination, Route};
use velody_logic::weather::Coordinate;
use velody_out::places::PlacesError;
use velody_serve::{Stop, Turnstile};

use crate::harness::{Rig, judge, number, object, phone, settle, tasks, text};

/// A frame as a number both sides can tell.
fn level(audio: &[f32]) -> f64 {
    audio.iter().zip((1..=97_u32).cycle()).map(|(sample, weight)| f64::from(weight) * (f64::from(*sample) * 1000.0).round()).sum()
}

/// `synthesize`: a sound whose length follows the words; it can fail.
pub(crate) fn voice(rig: &Rig, scene: &Value) -> Synthesize {
    let rig = rig.clone();
    let table = object(&scene["voice"]);
    let delay = scene.get("voice_delay").and_then(Value::as_f64).unwrap_or(0.07);
    Rc::new(move |piece: String| {
        rig.note(json!(["synthesize", piece]));
        let (delay, fails) = table.get(&piece).map_or((delay, false), |told| (told[0].as_f64().unwrap(), told[1] == "fail"));
        let rig = rig.clone();
        Box::pin(async move {
            rig.clock.sleep(delay).await;
            if fails {
                return Err(Stop::Failed("no voice".into()));
            }
            // silence, so long a voice as the words are, silence
            let voiced = piece.chars().count().saturating_mul(200);
            let mut sound = vec![0.0_f32; voiced.saturating_add(3000)];
            sound.iter_mut().skip(1000).take(voiced).for_each(|sample| *sample = 0.25);
            Ok(Rc::from(sound))
        })
    })
}

struct Hall {
    rig: Rig,
    core: Rc<Core>,
    scene: Value,
    background: Rc<Tasks>,
    phone: PhoneRef,
    floor: Turnstile,
    frames_left: Cell<u64>,
}

struct World(Rc<Hall>);

/// Not reached by a speech.
fn other<T>() -> T {
    panic!("a speech has no use for this")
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
        other()
    }

    fn send<'a>(&'a self, _session: &'a PhoneRef, payload: String) -> Call<'a, Result<(), Stop>> {
        self.0.rig.note(json!(["send", payload]));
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

    fn release_haru<'a>(&'a self, phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>> {
        self.0.rig.note(json!(["release_haru", phone.borrow().busy_actions]));
        Box::pin(async { Ok(()) })
    }

    fn report<'a>(&'a self, _phone: &'a PhoneRef, _words: &'a str, _again: bool, _passing: bool) -> Call<'a, Result<bool, Stop>> {
        other()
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

    fn address<'a>(&'a self, phone: &'a PhoneRef, speech: &'a Rc<Speech>) -> Call<'a, Result<(), Stop>> {
        Box::pin(async move {
            self.0.rig.note(json!(["address"]));
            phone.borrow_mut().cut = false;
            speech.perform(phone).await?;
            let seen = {
                let phone = phone.borrow();
                let transcript: Vec<Value> = phone
                    .transcript
                    .iter()
                    .map(|line| {
                        let (role, said) = line.for_mind(&self.0.core.phrases);
                        json!([role, said.text, said.heard])
                    })
                    .collect();
                let context = phone.context.borrow();
                let guests = context.guests.as_ref().unwrap().borrow();
                let line = guests.line.as_ref().map(|line| line.text());
                let lasts = ((guests.until - guests.began) * 100.0).round() / 100.0;
                json!(["addressed", phone.said, transcript, line, lasts])
            };
            self.0.rig.note(seen);
            Ok(())
        })
    }

    fn send_json<'a>(&'a self, _phone: &'a PhoneRef, payload: String) -> Call<'a, Result<bool, Stop>> {
        self.0.rig.note(json!(["send_json", payload]));
        Box::pin(async { Ok(true) })
    }

    fn play_frame<'a>(&'a self, phone: &'a PhoneRef, audio: &'a [f32]) -> Call<'a, Result<bool, Stop>> {
        Box::pin(async move {
            if phone.borrow().cut || self.0.frames_left.get() == 0 {
                return Ok(false);
            }
            self.0.frames_left.set(self.0.frames_left.get().saturating_sub(1));
            self.0.rig.note(json!(["frame", level(audio)]));
            velody_gateway::spawn::wait(self.0.rig.clock.sleep(0.1)).await?;
            Ok(true)
        })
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

    fn stage_speech(&self, device: &str, to: &str, occasion: &str) -> String {
        self.0.rig.note(json!(["stage.speech", device, to, occasion]));
        "m1".to_owned()
    }

    fn stage_thought(&self, moment: &str, text: &str) {
        self.0.rig.note(json!(["stage.thought", moment, text]));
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

    fn sources<'a>(&'a self, queries: &'a [String], names: &'a [String]) -> Call<'a, Result<Vec<Page>, String>> {
        self.0.rig.note(json!(["sources", queries, names]));
        let told = self.0.scene.get("sources").cloned().unwrap_or_else(|| json!([0.3, []]));
        Box::pin(async move {
            self.0.rig.clock.sleep(told[0].as_f64().unwrap()).await;
            let pages = told[1].as_array().ok_or_else(|| "OSError".to_owned())?;
            let field = |page: &Value, key: &str| page[key].as_str().unwrap().to_owned();
            Ok(pages
                .iter()
                .map(|page| Page {
                    name: field(page, "name"),
                    title: field(page, "title"),
                    date: field(page, "date"),
                    text: field(page, "text"),
                })
                .collect())
        })
    }

    fn write<'a>(&'a self, messages: &'a [Value], mut on: Box<dyn FnMut(&str) + 'a>) -> Call<'a, Result<(), String>> {
        self.0.rig.note(json!(["write", "speech", messages, 4000]));
        let mut written: VecDeque<Value> = self.0.scene["written"].as_array().cloned().unwrap_or_default().into();
        Box::pin(async move {
            while let Some(told) = written.pop_front() {
                self.0.rig.clock.sleep(told[0].as_f64().unwrap()).await;
                on(told[1].as_str().ok_or_else(|| "the writer is away".to_owned())?);
            }
            Ok(())
        })
    }

    fn check<'a>(&'a self, messages: &'a [Value], _within: f64) -> Call<'a, Result<String, String>> {
        self.0.rig.note(json!(["check", messages]));
        let asked = messages[1]["content"].as_str().unwrap();
        let sentence = asked.rsplit("문장: ").next().unwrap();
        let told = self.0.scene["check"].get(sentence).cloned().unwrap_or_else(|| json!([0.2, "0"]));
        Box::pin(async move {
            self.0.rig.clock.sleep(told[0].as_f64().unwrap()).await;
            match told[1].as_str().unwrap() {
                "fail" => Err("OSError".to_owned()),
                reply => Ok(reply.to_owned()),
            }
        })
    }
}

async fn scene(scene: Value) -> Vec<Value> {
    let rig = Rig::new();
    let core = rig.core(Deps { synthesize: Some(voice(&rig, &scene)), ..Deps::default() });
    let (phone, _line) = phone(&core, "p1").await;
    {
        let mut phone = phone.borrow_mut();
        phone.device = "d1".to_owned();
        phone.sounds.music = scene["music"] == true;
        let lately = scene["jokes"].as_array().into_iter().flatten().map(|joke| joke.as_str().unwrap().to_owned());
        phone.context.borrow_mut().speech.jokes = lately.collect();
    }
    let frames_left = Cell::new(scene.get("frames_left").and_then(Value::as_u64).unwrap_or(u64::MAX));
    let hall = Rc::new(Hall {
        rig: rig.clone(),
        core,
        scene: scene.clone(),
        background: tasks(),
        phone: Rc::clone(&phone),
        floor: Turnstile::default(),
        frames_left,
    });
    let running = tasks();
    let mut talk: Option<Rc<Speech>> = None;
    for step in scene["steps"].as_array().unwrap() {
        rig.at(number(step, "at")).await;
        match text(step, "do") {
            "new" => talk = Some(Speech::around(Rc::new(World(Rc::clone(&hall))), &hall.phone, text(step, "words"))),
            "to" => {
                let audience = Audience::of(&step["raw"], text(step, "words"), text(step, "before"));
                rig.note(json!(["audience", audience.to, audience.occasion, audience.wish, audience.names]));
                talk.as_ref().unwrap().to(audience);
            }
            name @ ("ready" | "run") => {
                let talk = Rc::clone(talk.as_ref().unwrap());
                let (rig, name) = (rig.clone(), name.to_owned());
                running.spawn("step", |_| async move {
                    let outcome = if name == "ready" { talk.ready().await } else { talk.run().await };
                    match outcome {
                        Ok(()) => rig.note(json!([name, null])),
                        Err(Stop::Cancelled) => rig.note(json!([name, "cancelled"])),
                        Err(Stop::Failed(why)) => panic!("{why}"),
                    }
                    Ok(())
                });
            }
            "drop" => talk.as_ref().unwrap().abandon().await.unwrap(),
            "hears" => {
                let handled = talk.as_ref().unwrap().hears(text(step, "text"), step["whole"] == true);
                rig.note(json!(["hears", text(step, "text"), handled]));
            }
            "stop" => talk.as_ref().unwrap().stop(text(step, "why")),
            other => panic!("no step {other}"),
        }
    }
    rig.at(number(&scene, "until")).await;
    running.cancel();
    hall.background.cancel();
    settle().await;
    {
        let phone = phone.borrow();
        rig.note(json!(["end", phone.busy_actions, phone.context.borrow().speech.jokes, phone.said]));
    }
    rig.entries.take()
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn speeches_go_as_the_python_gives_them() {
    let more = |script: &Value| {
        let audiences: Vec<Value> = script["audiences"]
            .as_array()
            .unwrap()
            .iter()
            .map(|case| {
                let words = case[1].as_str().unwrap();
                let audience = Audience::of(&case[0], words, case[2].as_str().unwrap());
                let guests = Guests { audience, began: 0.0, until: 0.0, line: None };
                let told = guests.for_mind();
                let audience = guests.audience;
                json!([audience.to, audience.occasion, audience.wish, audience.names, told])
            })
            .collect();
        vec![("(audiences)".to_owned(), Value::Array(audiences))]
    };
    judge("speech", scene, more).await;
}
