//! What the scenes of every course stand on: a clock moved by hand, a trace, a phone, and the comparison.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::rc::Rc;

use serde_json::{Map, Value, json};
use tokio::task::LocalSet;
use velody_gateway::config::Config;
use velody_gateway::deps::Deps;
use velody_gateway::gateway::Core;
use velody_gateway::line;
use velody_gateway::phone::{Phone, PhoneRef};
use velody_gateway::spawn::Tasks;
use velody_serve::socket::{Incoming, Limits};
use velody_serve::{Cancel, Chance, Clock, Ids};

pub(crate) const BASE: f64 = 1000.0;
const WALL: f64 = 1_830_000_000.0;

pub(crate) type Entries = Rc<RefCell<Vec<Value>>>;

/// A scene's clock and what has been seen in it.
#[derive(Clone)]
pub(crate) struct Rig {
    pub(crate) clock: Clock,
    pub(crate) entries: Entries,
}

impl Rig {
    pub(crate) fn new() -> Self {
        Self { clock: Clock::by_hand(BASE, WALL), entries: Entries::default() }
    }

    /// `[time, what...]`, as the Python's trace writes it.
    pub(crate) fn note(&self, what: Value) {
        let mut entry = vec![json!(rel(self.clock.mono()))];
        entry.extend(what.as_array().cloned().unwrap_or_default());
        self.entries.borrow_mut().push(Value::Array(entry));
    }

    pub(crate) async fn at(&self, at: f64) {
        self.clock.sleep_until(BASE + at).await;
    }

    pub(crate) fn core(&self, deps: Deps) -> Rc<Core> {
        Core::new(Config::read().unwrap(), self.clock.clone(), Ids::Random, Chance::First, deps).unwrap()
    }
}

pub(crate) fn rel(at: f64) -> Value {
    if at == f64::NEG_INFINITY { json!("-inf") } else { json!(((at - BASE) * 100.0).round() / 100.0) }
}

pub(crate) fn absolute(at: &Value) -> f64 {
    at.as_f64().map_or(f64::NEG_INFINITY, |at| BASE + at)
}

pub(crate) fn text<'a>(step: &'a Value, key: &str) -> &'a str {
    step.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub(crate) fn number(step: &Value, key: &str) -> f64 {
    step.get(key).and_then(Value::as_f64).unwrap_or_default()
}

pub(crate) fn object(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

/// A phone with a line that nobody reads; what is kept alive with it.
pub(crate) async fn phone(core: &Rc<Core>, id: &str) -> (PhoneRef, (Incoming, tokio::io::DuplexStream)) {
    let (near, far) = tokio::io::duplex(1 << 16);
    // no ping comes before the scene is over
    let limits = Limits { ping_every: 1e9, ..Limits::new(1 << 16) };
    let (socket, incoming) = velody_serve::socket::open(near, limits, core.clock.clone(), &Cancel::new()).await;
    let state = line::State { socket, aecho_declared: false };
    let phone = Phone::new(Rc::clone(core), id.to_owned(), state, &Cancel::new());
    (Rc::new(RefCell::new(phone)), (incoming, far))
}

pub(crate) fn tasks() -> Rc<Tasks> {
    Rc::new(Tasks::new(&Cancel::new()))
}

/// Lets what a cancel has woken run to its end.
pub(crate) async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

fn script(name: &str, ending: &str) -> Value {
    let path = format!("{}/tests/scripts/{name}{ending}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

/// Runs every scene of a script and holds what it does against the Python's. All differences are told at once, each with
/// what stood before it.
pub(crate) async fn judge<F: Future<Output = Vec<Value>>>(
    name: &str,
    scene_of: impl Fn(Value) -> F,
    more: impl Fn(&Value) -> Vec<(String, Value)>,
) {
    let (script, expected) = (script(name, ".json"), script(name, ".trace.json"));
    let mut wrong = String::new();
    for scene in script["scenes"].as_array().unwrap() {
        let title = text(scene, "name").to_owned();
        let seen = LocalSet::new().run_until(scene_of(scene.clone())).await;
        differs(&title, &expected[&title], &Value::Array(seen), &mut wrong);
    }
    for (title, seen) in more(&script) {
        differs(&title, &expected[&title], &seen, &mut wrong);
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// Equality of JSON in which `8` is `8.0`: `round()` leaves a whole number whole where the Rust figure is a fraction,
/// and nobody who reads JSON can tell them apart.
fn same(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::Number(one), Value::Number(other)) => one.as_f64() == other.as_f64(),
        (Value::Array(one), Value::Array(other)) => one.len() == other.len() && one.iter().zip(other).all(|(one, other)| same(one, other)),
        (Value::Object(one), Value::Object(other)) => {
            one.len() == other.len() && one.iter().all(|(key, one)| other.get(key).is_some_and(|other| same(one, other)))
        }
        _ => one == other,
    }
}

fn differs(title: &str, expected: &Value, seen: &Value, wrong: &mut String) {
    if same(expected, seen) {
        return;
    }
    let (Some(expected), Some(seen)) = (expected.as_array(), seen.as_array()) else {
        writeln!(wrong, "== {title}\n python: {expected}\n rust:   {seen}").unwrap();
        return;
    };
    let at = expected.iter().zip(seen).position(|(a, b)| !same(a, b)).unwrap_or_else(|| expected.len().min(seen.len()));
    writeln!(wrong, "== {title}: entry {at} of {} (rust has {})", expected.len(), seen.len()).unwrap();
    for entry in expected.iter().take(at).skip(at.saturating_sub(3)) {
        writeln!(wrong, "   both:   {}", cut(entry)).unwrap();
    }
    for entry in expected.iter().skip(at).take(3) {
        writeln!(wrong, "   python: {}", cut(entry)).unwrap();
    }
    for entry in seen.iter().skip(at).take(3) {
        writeln!(wrong, "   rust:   {}", cut(entry)).unwrap();
    }
}

fn cut(entry: &Value) -> String {
    entry.to_string().chars().take(900).collect()
}
