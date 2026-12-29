//! `support.py`: conversation support with the stage, the models, both ears and what other slices do played, its store
//! real. Every message, question to a model, card, log line and kept record is compared, with its time.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use serde_json::{Map, Value, json};
use tracing::field::{Field, Visit};
use tracing::{Event, Metadata, Subscriber, span};
use velody_gateway::config::Config;
use velody_gateway::deps::{Deps, Later, Overhear, Recall};
use velody_gateway::gateway::Core;
use velody_gateway::phone::{Mode, PhoneRef};
use velody_gateway::spawn::Tasks;
use velody_gateway::support::{self, Hands, Support};
use velody_logic::support_store::Kind;
use velody_logic::voice_gateway::sound::FRAME_SECONDS;
use velody_serve::{Chance, Clock, Ids, Stop};
use velody_store::support_store::{Card, Search, Store};

use crate::harness::{BASE, Rig, judge, number, object, phone, tasks, text};

/// The wall clock of the scenes: small, so that both sides round a moment alike.
const WALL: f64 = 1_000_000.0;
const FRAME_SAMPLES: usize = 3200;

thread_local! {
    static HEARING: RefCell<Option<Rig>> = const { RefCell::new(None) };
}

/// A run of one letter as its letter and length, as the Python's recorder writes it.
fn short(value: Value) -> Value {
    match value {
        Value::String(said) => {
            let mut out = String::new();
            let mut letters = said.chars().peekable();
            while let Some(letter) = letters.next() {
                let mut run = 1_usize;
                while letter != '\n' && letters.next_if_eq(&letter).is_some() {
                    run = run.saturating_add(1);
                }
                if run > 100 {
                    out.push(letter);
                    out.push('x');
                    out.push_str(&run.to_string());
                } else {
                    out.extend(std::iter::repeat_n(letter, run));
                }
            }
            Value::String(out)
        }
        Value::Array(all) => Value::Array(all.into_iter().map(short).collect()),
        Value::Object(all) => Value::Object(all.into_iter().map(|(key, one)| (key, short(one))).collect()),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_)) => other,
    }
}

fn note(rig: &Rig, what: Value) {
    rig.note(short(what));
}

/// The log lines of the module, among all the rest. The words of an error differ between the languages: they are cut.
struct Journal;

#[derive(Default)]
struct Message(String);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for Journal {
    fn enabled(&self, about: &Metadata<'_>) -> bool {
        about.target().starts_with("velody.")
    }

    fn new_span(&self, _attributes: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }

    fn record(&self, _span: &span::Id, _values: &span::Record<'_>) {}

    fn record_follows_from(&self, _span: &span::Id, _follows: &span::Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut message = Message::default();
        event.record(&mut message);
        let mut said = message.0;
        for cut in
            ["nobody could look: ", "not understood: ", "no account of a day: ", "no sense of the place: ", "crashed and begins again"]
        {
            if let Some(at) = said.find(cut) {
                said.truncate(at.saturating_add(cut.trim_end_matches([':', ' ']).len()));
            }
        }
        if said.contains("no summary of ")
            && !said.contains("too little")
            && let Some(at) = said.rfind(": ")
        {
            said.truncate(at);
        }
        let level = match *event.metadata().level() {
            tracing::Level::ERROR => "ERROR",
            tracing::Level::WARN => "WARNING",
            _ => "INFO",
        };
        HEARING.with_borrow(|rig| {
            if let Some(rig) = rig {
                note(rig, json!(["log", level, said]));
            }
        });
    }

    fn enter(&self, _span: &span::Id) {}

    fn exit(&self, _span: &span::Id) {}
}

/// What the outside will say, in turn: after so long, this.
type Turns = Rc<RefCell<VecDeque<(f64, Value)>>>;

fn turns(scene: &Value, key: &str) -> Turns {
    let all = scene[key].as_array().into_iter().flatten().map(|turn| (turn[0].as_f64().unwrap(), turn[1].clone()));
    Rc::new(RefCell::new(all.collect()))
}

async fn later(rig: Rig, turns: Turns, otherwise: (f64, Value)) -> Result<Value, String> {
    let next = turns.borrow_mut().pop_front();
    let (delay, answer) = next.unwrap_or(otherwise);
    rig.clock.sleep(delay).await;
    if answer == "fail" { Err("away".to_owned()) } else { Ok(answer) }
}

struct Played {
    rig: Rig,
    model: Turns,
    notes: Turns,
    sense: Turns,
    systems: Rc<RefCell<Vec<String>>>,
    lyrics: RefCell<String>,
}

struct Play(Rc<Played>);

impl Play {
    fn waits(&self, what: &str) -> Later<Result<(), Stop>> {
        let rig = self.0.rig.clone();
        note(&rig, json!([what]));
        Box::pin(async move {
            rig.clock.sleep(0.05).await;
            Ok(())
        })
    }
}

impl Hands for Play {
    fn goes_silent(&self, _phone: PhoneRef) -> Later<Result<(), Stop>> {
        self.waits("goes_silent")
    }

    fn may_speak(&self, _phone: PhoneRef) -> Later<Result<(), Stop>> {
        self.waits("may_speak")
    }

    fn unheard(&self, _phone: PhoneRef, words: String) -> Later<Result<(), Stop>> {
        note(&self.0.rig, json!(["unheard", words, true]));
        Box::pin(async { Ok(()) })
    }

    fn lyrics_now(&self, phone: &PhoneRef) -> String {
        if phone.borrow().music_playing() { self.0.lyrics.borrow().clone() } else { String::new() }
    }

    fn support(&self, device: &str, state: &Map<String, Value>) {
        note(&self.0.rig, json!(["support", device, state]));
    }

    fn card(&self, device: &str, card: &Value) {
        let mut card = card.clone();
        card["at"] = relative(&card["at"]);
        note(&self.0.rig, json!(["card", device, card]));
    }

    fn cards_away(&self, device: &str) {
        note(&self.0.rig, json!(["cards_away", device]));
    }

    fn ask(&self, role: &'static str, system: String, user: String, max_tokens: i64, within: f64) -> Later<Result<String, String>> {
        let played = Rc::clone(&self.0);
        let index = {
            let mut systems = played.systems.borrow_mut();
            systems.iter().position(|had| *had == system).unwrap_or_else(|| {
                systems.push(system);
                systems.len().saturating_sub(1)
            })
        };
        note(&played.rig, json!(["ask", role, index, user, max_tokens, within]));
        let (turns, otherwise) = if role == "notes" {
            (Rc::clone(&played.notes), (0.1, json!("{}")))
        } else {
            (Rc::clone(&played.model), (0.3, json!(r#"{"situation": "", "sure": 0.0, "card": null}"#)))
        };
        let rig = played.rig.clone();
        Box::pin(async move { later(rig, turns, otherwise).await.map(|said| said.as_str().unwrap().to_owned()) })
    }

    fn sense(&self, audio: Rc<Vec<f32>>) -> Later<Result<Vec<(String, f64)>, String>> {
        note(&self.0.rig, json!(["sense", audio.len()]));
        let (rig, turns) = (self.0.rig.clone(), Rc::clone(&self.0.sense));
        Box::pin(async move {
            let sounds = later(rig, turns, (0.1, json!({}))).await?;
            Ok(object(&sounds).into_iter().map(|(name, share)| (name, share.as_f64().unwrap())).collect())
        })
    }
}

/// A moment of the wall clock relative to the scene's start; what is none stays.
fn relative(at: &Value) -> Value {
    at.as_f64().map_or(Value::Null, |at| json!(((at - WALL) * 100.0).round() / 100.0))
}

fn overhear(rig: &Rig, scene: &Value) -> Overhear {
    let (rig, ear) = (rig.clone(), turns(scene, "ear"));
    Rc::new(move |wav: Vec<u8>, words: String| {
        note(&rig, json!(["ear", words, wav.len()]));
        let (rig, ear) = (rig.clone(), Rc::clone(&ear));
        Box::pin(async move {
            let said = later(rig, ear, (0.3, json!(""))).await;
            said.map(|said| said.as_str().unwrap().to_owned()).map_err(|why| Stop::Failed(why.into()))
        })
    })
}

fn recall(rig: &Rig, scene: &Value) -> Option<Recall> {
    scene.get("recall")?;
    let (rig, found) = (rig.clone(), turns(scene, "recall"));
    Some(Rc::new(move |question: String, most: usize| {
        note(&rig, json!(["recall", question, most]));
        let (rig, found) = (rig.clone(), Rc::clone(&found));
        Box::pin(async move {
            let found = later(rig, found, (0.1, json!([]))).await.unwrap();
            Ok(found.as_array().unwrap().iter().map(object).collect())
        })
    }))
}

struct Scene {
    rig: Rig,
    core: Rc<Core>,
    phone: PhoneRef,
    played: Rc<Played>,
    /// The records that were laid ready, and when each began.
    records: Vec<(String, f64)>,
}

impl Scene {
    fn make(&self) {
        let store = Arc::new(Store::new(&self.core.config.support_db).unwrap());
        let made = Support::with(&self.core, &self.phone, Rc::new(Play(Rc::clone(&self.played))), store).unwrap();
        self.phone.borrow_mut().support = Some(made);
    }

    fn support(&self) -> Rc<Support> {
        self.phone.borrow().support.clone().unwrap()
    }

    fn id(&self) -> String {
        self.core.ids.hex(12).unwrap()
    }

    /// The store as the scene finds it.
    fn seed(&mut self, scene: &Value) {
        let store = Store::new(&self.core.config.support_db).unwrap();
        let seed = &scene["seed"];
        if seed["on"] == true {
            store.set_mode("test", true, text(seed, "situation"), text(seed, "hint"), WALL).unwrap();
        }
        for one in seed["records"].as_array().into_iter().flatten() {
            let at = WALL + number(one, "at");
            let record = self.id();
            store.begin(&record, text(one, "device"), at).unwrap();
            let mut last = 0;
            for line in one["lines"].as_array().unwrap() {
                let words = line[2].as_str().map_or_else(
                    || line[2][0].as_str().unwrap().repeat(usize::try_from(line[2][1].as_u64().unwrap()).unwrap()),
                    str::to_owned,
                );
                last = store.line(&record, at + line[0].as_f64().unwrap(), &words, Kind::of(line[1].as_str().unwrap()).unwrap()).unwrap();
            }
            if let Some(situation) = one["situation"].as_str() {
                store.place(&record, situation, "").unwrap();
            }
            if let Some(summary) = one.get("summary") {
                store.summarise(&record, text(summary, "title"), summary, last).unwrap();
            }
            if one["ended"] == true {
                store.end(&record).unwrap();
            }
            self.records.push((record, at));
        }
        for outcome in scene["outcomes"].as_array().into_iter().flatten() {
            let (kind, how) = (outcome[0].as_str().unwrap(), outcome[1].as_str().unwrap());
            let record = self.id();
            store.begin(&record, "seeded", WALL - 500_000.0).unwrap();
            for n in 0..outcome[2].as_u64().unwrap() {
                let id = format!("{kind}{how}{n}");
                let card =
                    Card { id: id.clone(), at: Some(WALL - 100.0), kind: kind.to_owned(), title: "x".to_owned(), text: String::new() };
                store.card(&record, &card, WALL).unwrap();
                store.outcome(&id, how).unwrap();
            }
        }
    }

    /// What is in the store when the scene is over.
    fn kept(&self) {
        let store = Store::new(&self.core.config.support_db).unwrap();
        note(&self.rig, json!(["mode", serde_json::to_value(store.mode("test").unwrap()).unwrap()]));
        let mut heads = store.records(&Search { limit: -1, ..Search::default() }).unwrap();
        heads.sort_by(|a, b| a.head.id.cmp(&b.head.id));
        let records: Vec<Value> = heads
            .into_iter()
            .map(|found| {
                let mut record = serde_json::to_value(store.record(&found.head.id, 0).unwrap().unwrap()).unwrap();
                for key in ["began", "ended", "last"] {
                    record[key] = relative(&record[key]);
                }
                for part in ["lines", "cards"] {
                    for one in record[part].as_array_mut().unwrap() {
                        one["at"] = relative(&one["at"]);
                    }
                }
                record
            })
            .collect();
        note(&self.rig, json!(["store", records]));
    }

    fn step(&mut self, step: &Value, work: &Tasks, raised: &Rc<RefCell<Vec<usize>>>, n: usize) {
        let (phone, rig) = (Rc::clone(&self.phone), self.rig.clone());
        let flag = |key: &str| step[key] == true;
        match text(step, "do") {
            "switch" => {
                let (on, hint) = (flag("on"), text(step, "hint").to_owned());
                work.spawn("switch", |_| async move { support::switch(&phone, on, &hint).await });
            }
            "heard" => {
                let (words, held, at) = (text(step, "text").to_owned(), flag("held"), self.rig.clock.wall());
                work.spawn("heard", |_| async move { support::heard(&phone, &words, at, held).await });
            }
            "touched" => {
                let (act, value) = (text(step, "do_").to_owned(), text(step, "value").to_owned());
                let raised = Rc::clone(raised);
                work.spawn("touched", |_| async move {
                    if support::touched(&phone, &act, &value).await.is_err() {
                        raised.borrow_mut().push(n);
                    }
                    Ok(())
                });
            }
            "speak" => {
                let count = |key: &str| usize::try_from(step[key].as_u64().unwrap()).unwrap();
                let (voiced, quiet, held) = (count("voiced"), count("quiet"), flag("held"));
                let start = rig.clock.mono();
                work.spawn("speak", |_| async move {
                    for n in 0..voiced.saturating_add(quiet) {
                        rig.clock.sleep_until(start + f64::from(u32::try_from(n).unwrap()) * FRAME_SECONDS).await;
                        let level = if n < voiced { 0.1 } else { 0.0 };
                        support::listen(&phone, &[level; FRAME_SAMPLES], held);
                    }
                    Ok(())
                });
            }
            "flush" => support::flush(&phone, flag("held")),
            "tell" => {
                let words = text(step, "text").to_owned();
                work.spawn("tell", |_| async move { support::tell(&phone, &words).await });
            }
            "tell_stage" => support::tell_stage(&phone),
            "busy" => note(&rig, json!(["busy", self.support().busy(rig.clock.wall())])),
            "mode" => phone.borrow_mut().mode = if text(step, "value") == "idle" { Mode::Idle } else { Mode::Continuous },
            "location" => phone.borrow_mut().location = Some(object(&step["value"])),
            "music" => {
                phone.borrow_mut().sounds.music = flag("value");
                *self.played.lyrics.borrow_mut() = text(step, "lyrics").to_owned();
            }
            "close" => support::close(&phone),
            "again" => self.make(),
            "add" => {
                let (record, at) = &self.records[usize::try_from(step["record"].as_u64().unwrap()).unwrap()];
                let store = Store::new(&self.core.config.support_db).unwrap();
                store.line(record, at + number(step, "offset"), text(step, "text"), Kind::Said).unwrap();
            }
            other => panic!("no step {other}"),
        }
    }
}

struct Room(PathBuf);

impl Room {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("velody-support-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

/// Calls to the outside that two tasks make at the same moment have no order (`decisions.md`): they are told by kind.
fn independent(mut entries: Vec<Value>) -> Vec<Value> {
    let call = |entry: &Value| matches!(entry[1].as_str(), Some("ask" | "ear" | "sense"));
    let mut from = 0;
    while from < entries.len() {
        let moment = entries[from][0].clone();
        let calls = entries.iter().skip(from).take_while(|entry| call(entry) && entry[0] == moment).count();
        if let Some(group) = entries.get_mut(from..from.saturating_add(calls)) {
            group.sort_by(|a, b| a[1].as_str().cmp(&b[1].as_str()));
        }
        from = from.saturating_add(calls.max(1));
    }
    entries
}

async fn run(bible: Value, scene: Value, systems: Rc<RefCell<Vec<String>>>) -> Vec<Value> {
    let room = Room::new();
    let rig = Rig { clock: Clock::by_hand(BASE, WALL), ..Rig::new() };
    HEARING.set(Some(rig.clone()));
    let _journal = tracing::subscriber::set_default(Journal);
    let mut config = Config::read().unwrap();
    config.support_db = room.0.join("support.db");
    config.bible_file = room.0.join("bible.json");
    velody_logic::sys::replace_file(&config.bible_file, 0o600, bible.to_string().as_bytes()).unwrap();
    let deps = Deps { overhear: Some(overhear(&rig, &scene)), recall: recall(&rig, &scene), ..Deps::default() };
    let core = Core::new(config, rig.clock.clone(), Ids::Counted(Arc::default()), Chance::First, deps).unwrap();
    let (phone, _line) = phone(&core, "p1").await;
    {
        let mut phone = phone.borrow_mut();
        phone.device = "test".to_owned();
        phone.mode = Mode::Continuous;
    }
    let played = Rc::new(Played {
        rig: rig.clone(),
        model: turns(&scene, "model"),
        notes: turns(&scene, "notes"),
        sense: turns(&scene, "sense"),
        systems,
        lyrics: RefCell::default(),
    });
    let mut playing = Scene { rig: rig.clone(), core, phone, played, records: Vec::new() };
    playing.seed(&scene);
    playing.make();
    let (work, raised) = (tasks(), Rc::default());
    for (n, step) in scene["steps"].as_array().unwrap().iter().enumerate() {
        rig.at(number(step, "at")).await;
        playing.step(step, &work, &raised, n);
    }
    rig.at(number(&scene, "until")).await;
    for _ in raised.borrow().iter() {
        note(&rig, json!(["raised", "ValueError"]));
    }
    support::close(&playing.phone);
    rig.clock.sleep(0.2).await;
    playing.kept();
    work.cancel();
    HEARING.set(None);
    independent(rig.entries.take())
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn talk_around_him_is_written_and_shown_and_summed_up_as_the_python_does_it() {
    let script: Value = serde_json::from_str(include_str!("../scripts/support.json")).unwrap();
    let bible = script["bible"].clone();
    let systems = Rc::new(RefCell::new(Vec::new()));
    let played = Rc::clone(&systems);
    judge(
        "support",
        move |scene| run(bible.clone(), scene, Rc::clone(&played)),
        |_| vec![("systems".to_owned(), json!(*systems.borrow()))],
    )
    .await;
}
