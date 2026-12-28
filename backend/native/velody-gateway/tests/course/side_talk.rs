//! `side_talk.py`: whom words are for, with an ear that is quick, slow, wrong or away.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use serde_json::{Value, json};
use velody_gateway::deps::{Deps, ForHer, Singing};
use velody_gateway::handover::{Handed, Sentence};
use velody_gateway::passed::Shows;
use velody_gateway::phone::{Line, Mode, PhoneRef, Question, Role, Words};
use velody_gateway::promise::Promise;
use velody_gateway::side_talk;
use velody_gateway::spawn::Tasks;
use velody_gateway::speech::{Audience, Guests};
use velody_logic::side_talk::{Mode as RuleMode, Sing};
use velody_serve::Stop;

use crate::harness::{Rig, absolute, judge, number, object, phone, rel, settle, tasks, text};

/// What a model is made to say: after so long, "yes", "no" or "fail".
async fn answer(rig: &Rig, table: &Value, words: &str) -> Result<bool, Stop> {
    // what the table does not name raises at once
    let Some(told) = table.get(words) else { return Err(Stop::Failed("the table names no answer".into())) };
    rig.clock.sleep(told[0].as_f64().unwrap()).await;
    match told[1].as_str().unwrap() {
        "fail" => Err(Stop::Failed("neither yes nor no".into())),
        said => Ok(said == "yes"),
    }
}

fn deps(rig: &Rig, scene: &Value) -> Deps {
    let mut deps = Deps::default();
    if scene.get("ear").is_some() {
        let (rig, table) = (rig.clone(), Rc::new(scene["ear"].clone()));
        let ear: ForHer = Rc::new(move |_core, words, turns, music| {
            let turns: Vec<Value> = turns.iter().map(|(role, line)| json!([role.as_str(), line])).collect();
            rig.note(json!(["ear", words, turns, music]));
            let (rig, table) = (rig.clone(), Rc::clone(&table));
            Box::pin(async move { answer(&rig, &table, &words).await })
        });
        deps.for_her = Some(ear);
    }
    if scene.get("singing").is_some() {
        let (rig, table) = (rig.clone(), Rc::new(scene["singing"].clone()));
        let singing: Singing = Rc::new(move |_core, words, _moment| {
            rig.note(json!(["singing", words]));
            let (rig, table) = (rig.clone(), Rc::clone(&table));
            Box::pin(async move { answer(&rig, &table, &words).await })
        });
        deps.singing = Some(singing);
    }
    deps
}

struct Talk {
    rig: Rig,
    phone: PhoneRef,
    /// The id of the words and of their line, by their text.
    kept: RefCell<HashMap<String, (u64, u64)>>,
}

impl Talk {
    fn state(&self, words: &str) -> Value {
        let phone = self.phone.borrow();
        let talk = &phone.side;
        let now = self.rig.clock.mono();
        let mode = match phone.mode {
            Mode::Tap => RuleMode::Tap,
            Mode::Continuous => RuleMode::Continuous,
            Mode::Idle => RuleMode::Other,
        };
        let last_user_voice = if phone.turn.last_user_voice == 0.0 { json!(0.0) } else { rel(phone.turn.last_user_voice) };
        json!({
            "aside_at": talk.aside_at.map(rel), "for_her_at": rel(talk.for_her_at), "spoke_at": rel(talk.spoke_at), "told_at": rel(talk.told_at),
            "refused": talk.refused, "doubtful": talk.doubtful, "waiting": talk.waiting.iter().map(|w| &w.text).collect::<Vec<_>>(),
            "why": talk.waiting.iter().map(|w| w.why.as_str()).collect::<Vec<_>>(), "speaking": talk.speaking.as_ref().map(|w| w.why.as_str()),
            "user_spoke": phone.turn.user_spoke, "last_user_voice": last_user_voice, "invited_at": rel(phone.invited_at),
            "transcript": phone.transcript.iter().map(|line| line.text()).collect::<Vec<_>>(), "assistant_text": phone.assistant_text,
            "said_aside": phone.said_aside, "weighing": talk.weighing(now), "undecided": talk.undecided(now), "others_talk": talk.others_talk(now, mode),
            "one_request": talk.one_request(mode), "last_words": rel(talk.last_words(phone.words_at)), "turned": talk.turned_to_her(),
            "vouches": talk.vouches(mode, words),
        })
    }

    fn set(&self, fields: &Value) {
        for (key, value) in object(fields) {
            let mut phone = self.phone.borrow_mut();
            match key.as_str() {
                "mode" => phone.mode = if value == "tap" { Mode::Tap } else { Mode::Continuous },
                "music" => phone.sounds.music = value == true,
                "question" => {
                    phone.question = (value == true).then(|| {
                        Rc::new(Question {
                            id: "q".to_owned(),
                            text: String::new(),
                            buttons: Vec::new(),
                            answered: Promise::default(),
                            posted_at: 0.0,
                            by_word: false,
                        })
                    });
                }
                "guests" => {
                    let until = if value == true { f64::INFINITY } else { 0.0 };
                    let guests = Guests { audience: Audience::default(), began: 0.0, until, line: None };
                    phone.context.borrow_mut().guests = Some(Rc::new(RefCell::new(guests)));
                }
                "boss_goes_on" => phone.transcribing = value == true,
                "assistant_last_voice" => phone.assistant_last_voice = absolute(&value),
                "said_at" => phone.said_at = absolute(&value),
                "words_at" => phone.words_at = absolute(&value),
                "utterance_began" => phone.voiced_since = absolute(&value),
                "said" => phone.said = value.as_str().unwrap().to_owned(),
                "assistant_text" => phone.assistant_text = value.as_str().unwrap().to_owned(),
                other => panic!("no field {other}"),
            }
        }
    }

    fn line(&self, role: Role, words: &str) -> Rc<Line> {
        let line = Line::new(role, Words::Plain(words.to_owned()));
        self.phone.borrow_mut().transcript.push(Rc::clone(&line));
        line
    }

    /// The steps that wait for nothing.
    fn step(&self, step: &Value) {
        let words = text(step, "text");
        let phone = &self.phone;
        match text(step, "do") {
            "set" => self.set(&step["fields"]),
            "lines" => {
                for line in step["lines"].as_array().unwrap() {
                    let role = if line[0] == "user" { Role::User } else { Role::Assistant };
                    self.line(role, line[1].as_str().unwrap());
                }
            }
            "begins" => side_talk::begins(phone, text(step, "reason")),
            "hears" => side_talk::hears(phone, words, absolute(&step["began"])),
            "hand" => {
                let line = self.line(Role::User, words);
                let done = |what: &'static str| {
                    let (rig, words) = (self.rig.clone(), words.to_owned());
                    Box::new(move || rig.note(json!([what, words]))) as Box<dyn FnOnce()>
                };
                let shows = Shows { show: done("show"), keep: done("keep"), unshow: Some(done("unshow")) };
                let id = side_talk::handed_over(phone, words, &line, shows, step["typed"] == true);
                self.kept.borrow_mut().insert(words.to_owned(), (id, line.id));
            }
            "judged" => {
                let hers = side_talk::judged(phone, words, text(step, "kind"));
                self.rig.note(json!(["judged", words, hers]));
            }
            "taken_back" => {
                let line = self.kept.borrow()[words].1;
                side_talk::taken_back(phone, line, step["answered"] == true);
            }
            "done_with" => side_talk::done_with(phone, words),
            "plays" => {
                let at = self.rig.clock.mono();
                phone.borrow_mut().side.plays(at, &object(&step["report"])).unwrap();
            }
            "sing_moment" => {
                let moment: Sing = serde_json::from_value(step["moment"].clone()).unwrap();
                phone.borrow().context.borrow_mut().sing = Some(moment);
            }
            "holds" => {
                let holds = side_talk::holds(phone, absolute(&step["until"]));
                self.rig.note(json!(["holds", holds]));
            }
            "counts" => {
                let counts = side_talk::counts(phone, absolute(&step["began"]));
                self.rig.note(json!(["counts", counts]));
            }
            "state" => {
                let state = self.state(words);
                self.rig.note(json!(["state", state]));
            }
            other => panic!("no step {other}"),
        }
    }

    /// The steps that may wait, as tasks of their own.
    fn run(self: &Rc<Self>, tasks: &Tasks, step: Value, within: Option<Rc<Handed>>) {
        let talk = Rc::clone(self);
        tasks.spawn("step", |_| async move {
            if let Some(handed) = &within {
                handed.enter()?;
            }
            let words = text(&step, "text").to_owned();
            let name = text(&step, "do").to_owned();
            let outcome = match name.as_str() {
                "lets_in" => {
                    let id = talk.kept.borrow()[&words].0;
                    side_talk::lets_in(&talk.phone, id).await
                }
                "reads" => side_talk::reads(&talk.phone, &words, text(&step, "kind")).await,
                "sings" => side_talk::sings(&talk.phone, &words, absolute(&step["began"])).await,
                _ => {
                    talk.step(&step);
                    return Ok(());
                }
            };
            match outcome {
                Ok(told) => talk.rig.note(json!([name, words, told])),
                Err(Stop::Cancelled) => talk.rig.note(json!([name, words, "cancelled"])),
                Err(Stop::Failed(why)) => panic!("{why}"),
            }
            Ok(())
        });
    }
}

async fn scene(scene: Value) -> Vec<Value> {
    let rig = Rig::new();
    let core = rig.core(deps(&rig, &scene));
    let (phone, _line) = phone(&core, "p1").await;
    let talk = Rc::new(Talk { rig: rig.clone(), phone: Rc::clone(&phone), kept: RefCell::default() });
    let steps = tasks();
    let mut requests: HashMap<String, Rc<Handed>> = HashMap::new();
    for step in scene["steps"].as_array().unwrap() {
        rig.at(number(step, "at")).await;
        match text(step, "do") {
            "request" => {
                requests.insert(text(step, "name").to_owned(), Handed::new("x".to_owned(), 0.0, false, &Sentence::default()));
            }
            "settle" => requests[text(step, "name")].settle(),
            "withdraw" => requests[text(step, "name")].withdraw(),
            _ => {
                let within = step.get("in").map(|name| Rc::clone(&requests[name.as_str().unwrap()]));
                if within.is_some() || matches!(text(step, "do"), "lets_in" | "reads" | "sings") {
                    talk.run(&steps, step.clone(), within);
                } else {
                    talk.step(step);
                }
            }
        }
    }
    rig.at(number(&scene, "until")).await;
    steps.cancel();
    phone.borrow().tasks.cancel();
    settle().await;
    rig.entries.take()
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn words_are_taken_for_hers_as_the_python_takes_them() {
    judge("side_talk", scene, |_| Vec::new()).await;
}
