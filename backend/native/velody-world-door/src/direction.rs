//! S10, the new side of `song_space.py` and `postcard.py`: the course in which models write a journey, over the real line
//! or as a script says on a paused clock, the chain of its scenes, and the postcard. The old side is
//! `kit/world/slices/space.py`; the two say their answers in the same words.

#[path = "../../velody-stage/src/direction/postcard.rs"]
mod postcard;
#[path = "../../velody-stage/src/direction/space.rs"]
mod space;
#[path = "../../velody-stage/src/direction/stock.rs"]
mod stock;

use crate::models::stage as models;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use space::{Ask, Catalogue, Described, Desk, Unwritten};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::rc::Rc;
use std::task::Poll;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use velody_logic::song_space::{self as rules, Plan, Scene, Told};
use velody_logic::sys;
use velody_serve::{Cancel, Clock, Stop, until};

/// Where the clock of a script begins.
const BEGAN: f64 = 1000.0;

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or("")
}

fn items(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn number(value: &Value, name: &str) -> Option<f64> {
    value.get(name).and_then(Value::as_f64)
}

fn words(value: Option<&Value>) -> Vec<String> {
    items(value).iter().filter_map(Value::as_str).map(str::to_owned).collect()
}

/// Normalize numbers and map keys, except that the page stacks forms in their insertion order.
fn same(value: Value) -> Value {
    match value {
        Value::Number(n) => n.as_f64().and_then(serde_json::Number::from_f64).map_or(Value::Null, Value::Number),
        Value::Array(list) => list.into_iter().map(same).collect(),
        Value::Object(mut map) => {
            map.sort_keys();
            for (key, entry) in &mut map {
                if key == "forms"
                    && let Value::Object(forms) = entry
                {
                    *entry = std::mem::take(forms).into_iter().map(|(name, form)| Value::Array(vec![name.into(), same(form)])).collect();
                } else {
                    *entry = same(entry.take());
                }
            }
            Value::Object(map)
        }
        other @ (Value::Null | Value::Bool(_) | Value::String(_)) => other,
    }
}

fn numbered<T>(value: Option<&Value>, of: impl Fn(&Value) -> T) -> BTreeMap<i64, T> {
    let rows = value.and_then(Value::as_object).into_iter().flatten();
    rows.filter_map(|(k, v)| Some((k.parse().ok()?, of(v)))).collect()
}

fn described_of(spec: &Value) -> Described {
    let sheet = spec.get("sheet").and_then(Value::as_object).into_iter().flatten();
    Described {
        about: text(spec, "about").to_owned(),
        scenes: items(spec.get("scenes")).to_vec(),
        text: numbered(spec.get("text"), |v| v.as_str().unwrap_or("").to_owned()),
        sheet: sheet.map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_owned())).collect(),
        ink: text(spec, "ink").to_owned(),
        palette: words(spec.get("palette")),
        seen: spec.get("seen").and_then(Value::as_object).cloned(),
        past: words(spec.get("past")),
        wishes: text(spec, "wishes").to_owned(),
        model: text(spec, "model").to_owned(),
        first: spec.get("first").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(0),
    }
}

/// The textures are not what is judged here: what the writing asked them for is.
fn library(story: &str) -> String {
    format!("library of <{story}>")
}

fn item(scenes: space::Scenes) -> Value {
    let (journey, made) = scenes;
    let made: Map<String, Value> = made.into_iter().map(|(k, v)| (k.to_string(), Value::Object(v))).collect();
    same(json!([journey, made]))
}

/// Over the real line, with the writers of the stage.
async fn described(models: models::Models, spec: &Value) -> Value {
    let catalogue: Catalogue = Rc::new(|story| Box::pin(std::future::ready(Ok(library(&story)))));
    let desk = Desk { clock: Clock::system(), ask: space::writer(models), catalogue };
    let (tell, mut parts) = mpsc::channel(1);
    drop(sys::local(Box::pin(space::course(desk, described_of(spec), tell, Cancel::new()))));
    let mut yields = Vec::new();
    let mut raised = Value::Null;
    while let Some(part) = parts.recv().await {
        match part {
            Ok(scenes) => yields.push(item(scenes)),
            Err(_why) => raised = json!("raised"),
        }
    }
    json!({"got": {"yields": yields, "raised": raised}})
}

#[derive(Clone)]
struct Log {
    clock: Clock,
    entries: Rc<RefCell<Vec<Value>>>,
}

impl Log {
    fn add(&self, mut what: Vec<Value>) {
        let at = ((self.clock.mono() - BEGAN) * 1000.0).round() / 1000.0;
        what.insert(0, json!(at));
        self.entries.borrow_mut().push(Value::Array(what));
    }
}

/// Who is asked: the director by its model, or the hand of one scene.
fn who_of(user: &str, model: &str) -> String {
    let scene = user.split_once("YOUR SCENE, S").and_then(|(_, after)| after.split_once(',')).map(|(k, _)| format!("S{k}"));
    scene.unwrap_or_else(|| model.to_owned())
}

/// The writers that a script describes: `answers[who]` is `[seconds, "text"|"fail", words]`. Like a thread, the asking
/// goes on when its asker has left.
fn scripted(answers: Value, log: Log, open: Rc<Cell<usize>>) -> Ask {
    Rc::new(move |asked, stop| {
        let who = who_of(&asked.user, &asked.model);
        log.add(vec!["ask".into(), who.clone().into(), asked.model.clone().into(), asked.system.into(), asked.user.into()]);
        let step = answers.get(&who).cloned().unwrap_or_else(|| json!([1.0, "fail", "nobody"]));
        let (tell, hear) = oneshot::channel();
        let (log, open) = (log.clone(), Rc::clone(&open));
        open.set(open.get().saturating_add(1));
        drop(sys::local(async move {
            log.clock.sleep(step.get(0).and_then(Value::as_f64).unwrap_or(0.0)).await;
            log.add(vec!["answered".into(), who.into(), stop.is_cancelled().into()]);
            let said = step.get(2).and_then(Value::as_str).unwrap_or("").to_owned();
            let failed = step.get(1).and_then(Value::as_str) == Some("fail");
            drop(tell.send(if failed { Err(Unwritten::Nothing(said)) } else { Ok(said) }));
            open.set(open.get().saturating_sub(1));
        }));
        hear
    })
}

/// The next thing the writing says, or that the caller cancelled or left meanwhile.
async fn play(spec: &Value, log: Log) {
    let open = Rc::new(Cell::new(0_usize));
    let ask = scripted(spec.get("answers").cloned().unwrap_or_default(), log.clone(), Rc::clone(&open));
    let (shelf, clock) = (number(spec, "catalogue").unwrap_or(0.0), log.clock.clone());
    let told = log.clone();
    let catalogue: Catalogue = Rc::new(move |story| {
        let (clock, told) = (clock.clone(), told.clone());
        Box::pin(async move {
            told.add(vec!["catalogue".into(), story.clone().into()]);
            clock.sleep(shelf).await;
            Ok(library(&story))
        }) as Pin<Box<dyn Future<Output = Result<String, Stop>>>>
    });
    let desk = Desk { clock: log.clock.clone(), ask, catalogue };
    let cancel = Cancel::new();
    let (tell, mut parts) = mpsc::channel(1);
    drop(sys::local(Box::pin(space::course(desk, described_of(spec), tell, cancel.clone()))));
    if let Some(at) = number(spec, "cancel") {
        let (clock, cancel) = (log.clock.clone(), cancel.clone());
        drop(sys::local(async move {
            clock.sleep(at).await;
            cancel.cancel();
        }));
    }
    let (busy, leave) = (number(spec, "consumer").unwrap_or(0.0), spec.get("leave_after").and_then(Value::as_u64));
    let mut taken = 0_u64;
    let ended = loop {
        // The consumer of Python is cancelled where it waits, at once.
        let next = {
            let mut cancelled = std::pin::pin!(cancel.cancelled());
            let mut part = std::pin::pin!(parts.recv());
            poll_fn(|cx| {
                if cancelled.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(None);
                }
                part.as_mut().poll(cx).map(Some)
            })
            .await
        };
        match next {
            None => break "cancelled",
            Some(None) => break "done",
            Some(Some(Err(Stop::Cancelled))) => break "cancelled",
            Some(Some(Err(Stop::Failed(_)))) => break "raised",
            Some(Some(Ok(scenes))) => {
                taken = taken.saturating_add(1);
                log.add(vec!["yield".into(), item(scenes)]);
                if leave == Some(taken) {
                    break "left";
                }
                // The first is taken at once: where Python writes on only when asked again, this writes on when it is taken.
                if taken > 1 && until(&cancel, log.clock.sleep(busy)).await.is_err() {
                    break "cancelled";
                }
            }
        }
    };
    drop(parts);
    log.add(vec!["end".into(), ended.into()]);
    // What is still asked ends by itself, and says whether it was told to stop.
    while open.get() > 0 {
        log.clock.sleep(1.0).await;
    }
}

async fn course(spec: &Value) -> Value {
    tokio::time::pause();
    // the timer counts whole milliseconds: begin on one, so that every time of the script is exact
    tokio::time::sleep(Duration::from_millis(1)).await;
    let log = Log { clock: Clock::by_hand(BEGAN, 0.0), entries: Rc::default() };
    play(spec, log.clone()).await;
    tokio::time::resume();
    json!({"got": log.entries.take()})
}

fn plans(of: &[Value]) -> Result<Vec<Plan>, serde_json::Error> {
    of.iter().cloned().map(serde_json::from_value).collect()
}

/// The scenes of a song by rule, what `edits` changes in them, and their chain in the steps of `cuts`: the first steps are
/// kept by the next one.
fn chain(spec: &Value) -> Result<Value, Stop> {
    let track: rules::Track = serde_json::from_value(spec.get("track").cloned().unwrap_or_default())?;
    let scenes: Vec<Scene> = items(spec.get("scenes")).iter().cloned().map(serde_json::from_value).collect::<Result<_, _>>()?;
    let lines: rules::Text = numbered(spec.get("text"), |v| v.as_str().unwrap_or("").to_owned()).into_iter().collect();
    let sheet = spec.get("sheet").and_then(Value::as_object).into_iter().flatten();
    let sheet = sheet.map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_owned())).collect();
    let genre = spec.get("genre").and_then(Value::as_str);
    let (journey, made) = rules::by_rule(&track, &scenes, &sheet, genre, &lines, &rules::track_seed(&track))?;
    let mut told = journey.scenes.unwrap_or_default();
    let mut made = made;
    for (k, plan) in made.iter_mut().enumerate() {
        let Some(edit) = spec.get("edits").and_then(|edits| edits.get(k.to_string())) else { continue };
        if let Some(row) = told.get_mut(k) {
            if let Some(link) = edit.get("link") {
                row.link = Some(rules::Nullable(link.as_str().map(str::to_owned)));
            }
            if let Some(thing) = edit.get("thing").and_then(Value::as_str) {
                row.thing = Some(thing.to_owned());
            }
        }
        if let Some(stunt) = edit.get("stunt").and_then(Value::as_str) {
            (plan.stunt, plan.accent) = (Some(stunt.to_owned()), Some(0.5));
        }
        if let Some(wet) = number(edit, "wet")
            && let Some(ground) = &mut plan.ground
        {
            ground.wet = Some(wet);
        }
        if edit.get("rain").is_some() {
            plan.atmosphere = Some(rules::Weather { kind: Some("rain".into()), ..rules::Weather::default() });
        }
    }
    let mut coming: Vec<(Scene, Told, Plan)> = scenes.into_iter().zip(told).zip(made).map(|((a, b), c)| (a, b, c)).collect();
    let mut kept = Vec::new();
    let mut dressed = 0_u32;
    let mut at = 0_usize;
    let mut out = Vec::new();
    let cuts = items(spec.get("cuts")).iter().filter_map(Value::as_u64).filter_map(|n| usize::try_from(n).ok());
    for cut in cuts.chain([usize::MAX]) {
        let rest = coming.split_off(cut.saturating_sub(at).min(coming.len()));
        at = at.saturating_add(coming.len());
        kept = rules::chain(kept, std::mem::replace(&mut coming, rest), |scene: &mut Plan| -> Result<(), Stop> {
            dressed = dressed.saturating_add(1);
            if let Some(floor) = scene.matters.as_mut().and_then(|matters| matters.get_mut("floor")) {
                floor.tile = Some(format!("dressed {dressed}"));
            }
            Ok(())
        })?;
        out.push(serde_json::to_value(&kept)?);
    }
    // What was kept is read again by whoever builds on it.
    let again = plans(items(out.last()))?;
    Ok(same(json!({"steps": out, "again": again})))
}

fn compose(args: &[Value]) -> Value {
    let description = args.first().and_then(Value::as_str).unwrap_or("");
    let night = args.get(1).and_then(Value::as_bool).unwrap_or(false);
    match postcard::compose(description, night, |prompt, side| format!("pic|postcard-{side}|{prompt}")) {
        Ok(made) => json!({"got": made}),
        Err(_why) => json!({"raises": "ValueError"}),
    }
}

fn landscape(png: &Value) -> Value {
    use velody_pil::{PilError, darkroom};

    let Ok(bytes) = STANDARD.decode(png.as_str().unwrap_or_default()) else { return json!({"not_asked": "invalid picture"}) };
    let raw = std::env::temp_dir().join("postcard.png");
    if sys::replace_file_unsynced(&raw, 0o600, &bytes).is_err() {
        return json!({"not_asked": "cannot write picture"});
    }
    let answer = darkroom::finish(&raw, darkroom::Look::Endless);
    if std::fs::remove_file(raw).is_err() {
        return json!({"not_asked": "cannot remove picture"});
    }
    match answer {
        Ok(webp) => {
            let digest: String = Sha256::digest(webp).iter().map(|byte| format!("{byte:02x}")).collect();
            json!({"got": {"webp": digest}})
        }
        Err(PilError::Framed) => json!({"got": {"framed": true}}),
        Err(why) => json!({"raises": why.to_string()}),
    }
}

pub(crate) async fn call(state: &crate::models::State, name: &str, args: &[Value]) -> Value {
    let spec = args.first().unwrap_or(&Value::Null);
    match name {
        "space.words" => match stock::words() {
            Ok((director, hand)) => json!({"got": [director, hand, postcard::BRIEF]}),
            Err(why) => json!({"raises": why.to_string()}),
        },
        "space.described" => state.run(described(state.models().clone(), spec)).await,
        "space.course" => state.run(course(spec)).await,
        "space.chain" => match chain(spec) {
            Ok(got) => json!({"got": got}),
            Err(_why) => json!({"raises": "raised"}),
        },
        "postcard.compose" => compose(args),
        "postcard.endless" => landscape(spec),
        _ => json!({"not_asked": format!("no call {name}")}),
    }
}

#[test]
fn nested_forms_keep_the_order_the_page_stacks_them() {
    let plan = json!({"steps": [[{"forms": {"tree": {"z": 1, "a": 2}, "boat": []}, "back": {"forms": ["tree", "boat"]}}]]});
    let want = json!({"steps": [[{"back": {"forms": ["tree", "boat"]}, "forms": [["tree", {"a": 2.0, "z": 1.0}], ["boat", []]]}]]});
    assert_eq!(same(plan).to_string(), want.to_string());
}
