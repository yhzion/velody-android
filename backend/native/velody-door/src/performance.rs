use crate::args::{Answer, Args, Asked, NotAsked, got, odd_keys, plain};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;
use velody_logic::cues::Patterns;
use velody_logic::performance::{Fault, Performance};
use velody_logic::song_space::{Scene, Sheet};

static PATTERNS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);
/// What the clock that only runs forward shows: the judge holds it still.
const MONOTONIC: f64 = 5000.0;

fn failed(fault: Fault) -> Asked {
    Ok(Answer::Raises(match fault {
        Fault::Key => "KeyError",
        Fault::Type => "TypeError",
        Fault::Value => "ValueError",
        Fault::Index => "IndexError",
        Fault::Overflow => "OverflowError",
        Fault::Attribute => "AttributeError",
        Fault::Memory => "MemoryError",
        Fault::Space(wrong) => return crate::song_space::answer(Err::<(), _>(wrong)),
        Fault::Sing(wrong) => return crate::sing_along::answer(Err::<(), _>(wrong)),
        Fault::Letters(wrong) => wrong.py_exception(),
    }))
}

fn read<T: DeserializeOwned>(of: &Value, name: &str) -> Result<T, NotAsked> {
    T::deserialize(of).map_err(|wrong| NotAsked(format!("{name}: {wrong}")))
}

/// Words of a song or of the sheet that are no text reach no typed caller.
fn texts_are_texts(of: &Map<String, Value>) -> Result<(), NotAsked> {
    let lyrics = of.get("lyrics").and_then(Value::as_array).into_iter().flatten();
    if lyrics.filter_map(|l| l.get("text")).any(|text| !text.is_string()) {
        return Err(NotAsked("a line that is no text".to_owned()));
    }
    Ok(())
}

/// A dict with numbers for keys stands as a list of pairs.
fn pairs<V: DeserializeOwned>(of: &Value) -> Result<Vec<(i64, V)>, NotAsked> {
    if of.as_object().is_some_and(Map::is_empty) { Ok(Vec::new()) } else { read(of, "a dict of numbers") }
}

/// The object of a case, and the screen it is on, the task that runs it and the sheet its look gives.
struct Given<'a> {
    fields: &'a Map<String, Value>,
    p: Performance,
}

fn given(of: &Value) -> Result<Given<'_>, NotAsked> {
    let fields = of.as_object().ok_or_else(|| NotAsked("no object".to_owned()))?;
    let mut p = Performance::default();
    for (name, v) in fields {
        match name.as_str() {
            "track" => p.track = read(v, name)?,
            "session" if !v.is_null() => {
                let away = v.get("$stub").and_then(|stub| stub.get("away")).map(plain);
                p.session = Some(away.map(|away| read(&away, "away")).transpose()?.unwrap_or_default());
            }
            "wishes" => p.wishes = read(v, name)?,
            "korean" => p.korean = pairs(v)?.into_iter().collect(),
            "listening" => p.listening = !v.is_null(),
            "translating" => p.translating = !v.is_null(),
            "describing" => p.describing = !v.is_null(),
            "inviting" => p.inviting = !v.is_null(),
            "beats" => p.beats = read(v, name)?,
            "text" => p.text = pairs(v)?,
            "parts" => p.parts = read(v, name)?,
            "rough" => p.rough = read(v, name)?,
            "lines" => p.lines = read(v, name)?,
            "place" => p.place = pairs(v)?,
            "sections" => p.sections = read(v, name)?,
            "whole" => p.whole = read(v, name)?,
            "scenes" => p.scenes = read(v, name)?,
            "measured" => p.measured = v.get("$event").and_then(Value::as_bool).unwrap_or_default(),
            "heard" => p.heard = v.get("$event").and_then(Value::as_bool).unwrap_or_default(),
            "at" => p.at = read(v, name)?,
            "since" => p.since = read(v, name)?,
            "along" => p.along = if v.as_object().is_some_and(Map::is_empty) { None } else { read(v, name)? },
            // what the rules do not read, and what is only there so that the Python can run
            _ => {}
        }
    }
    Ok(Given { fields, p })
}

impl Given<'_> {
    /// The fields a rule may change, as they are afterwards.
    fn fields_after(&self) -> Map<String, Value> {
        let p = &self.p;
        // what a rule only keeps or takes away is said as it was given
        let kept = |name: &str, there: bool| if there { self.fields.get(name).cloned().unwrap_or(Value::Null) } else { Value::Null };
        let fields = [
            ("track", json!(p.track)),
            ("korean", json!(p.korean.iter().collect::<Vec<_>>())),
            ("listening", kept("listening", p.listening)),
            ("translating", kept("translating", p.translating)),
            ("describing", kept("describing", p.describing)),
            ("inviting", kept("inviting", p.inviting)),
            ("beats", json!(p.beats)),
            ("text", json!(p.text)),
            ("parts", json!(p.parts)),
            ("rough", json!(p.rough)),
            ("lines", json!(p.lines)),
            ("place", json!(p.place)),
            ("sections", json!(p.sections)),
            ("whole", json!(p.whole)),
            ("measured", json!({"$event": p.measured})),
            ("heard", json!({"$event": p.heard})),
            ("at", json!(p.at)),
            ("since", json!(p.since)),
            ("along", kept("along", p.along.is_some())),
        ];
        fields.into_iter().map(|(name, v)| (name.to_owned(), v)).collect()
    }

    fn after(&self) -> Asked {
        changed(Value::Null, self.fields_after())
    }

    /// `concept.sheet`, as the case says it.
    fn sheet_of_concept(&self) -> Result<Sheet, NotAsked> {
        let sheet = self.fields.get("concept").and_then(|concept| concept.get("$stub")?.get("sheet"));
        read(&plain(sheet.ok_or_else(|| NotAsked("no sheet".to_owned()))?), "sheet")
    }

    /// `look.sheet()`, as the case says it.
    fn sheet(&self) -> Result<Sheet, NotAsked> {
        let sheet = self.fields.get("look").and_then(|look| look.get("$stub")?.get("sheet()"));
        read(&plain(sheet.ok_or_else(|| NotAsked("no sheet".to_owned()))?), "sheet")
    }
}

fn changed(got: Value, fields: Map<String, Value>) -> Asked {
    Ok(Answer::After(got, Map::from_iter([("0".to_owned(), Value::Object(fields))])))
}

pub(crate) fn call(name: &str, case: &Value) -> Asked {
    let args = &Args::from_line(case);
    // the object has dicts with numbers for keys; what it is handed has to have texts
    if case.get("args").and_then(Value::as_array).is_some_and(|all| all.iter().skip(1).any(odd_keys)) {
        return Err(NotAsked("a key that is no text".to_owned()));
    }
    let patterns = PATTERNS.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?;
    let name = name.strip_prefix("Performance.").ok_or_else(|| NotAsked(format!("not ported: {name}")))?;
    let mut given = given(args.arg(0, "self", None).unwrap_or(&Value::Null))?;
    let second = args.positional.get(1).unwrap_or(&Value::Null);
    texts_are_texts(&given.p.track)?;
    match name {
        "learn" => {
            let part = second.as_object().ok_or_else(|| NotAsked("part is no dict".to_owned()))?;
            texts_are_texts(part)?;
            if let Some(beats) = part.get("beats") {
                read::<Option<velody_logic::sing_along::Beats>>(beats, "beats")?;
            }
            if let Some(lines) = part.get("lines") {
                read::<Vec<velody_logic::sing_along::Line>>(lines, "lines")?;
            }
            match given.p.learn(part, MONOTONIC) {
                Ok(()) => given.after(),
                Err(fault) => failed(fault),
            }
        }
        "take" => {
            let track = second.as_object().ok_or_else(|| NotAsked("track is no dict".to_owned()))?;
            texts_are_texts(track)?;
            let done = given.fields.get("task").and_then(|t| t.get("$task")?.get("done")?.as_bool()).unwrap_or_default();
            match given.p.take(track, done) {
                Ok(_) => given.after(),
                Err(fault) => failed(fault),
            }
        }
        "_reword" => {
            let lyrics = second.as_array().ok_or_else(|| NotAsked("lyrics are no list".to_owned()))?;
            if lyrics.iter().filter_map(|l| l.get("text")).any(|text| !text.is_string()) {
                return Err(NotAsked("a line that is no text".to_owned()));
            }
            match given.p.reword(lyrics) {
                Ok(()) => given.after(),
                Err(fault) => failed(fault),
            }
        }
        "_divide" => match given.p.divide() {
            Ok(()) => given.after(),
            Err(fault) => failed(fault),
        },
        "_parts" => match given.p.scenes() {
            Ok(scenes) => got(scenes),
            Err(fault) => failed(fault),
        },
        "_colours" => match given.p.colours(&given.sheet_of_concept()?) {
            Ok(colours) => got(colours),
            Err(fault) => failed(fault),
        },
        "_next" => match given.p.next(&args.read::<Vec<Scene>>(1, "parts", None)?, MONOTONIC) {
            Ok(k) => got(k),
            Err(fault) => failed(fault),
        },
        "wish" => match given.p.wish(args.read(1, "wanted", None)?) {
            Ok(_) => {
                let mut fields = given.fields_after();
                fields.insert("wishes".to_owned(), second.clone());
                changed(Value::Null, fields)
            }
            Err(fault) => failed(fault),
        },
        "now" => got(given.p.now(MONOTONIC)),
        "clock" => {
            given.p.clock(args.number(1, "t")?, args.flag(2, "playing", false)?, MONOTONIC);
            given.after()
        }
        "_cues" => match given.p.cues(patterns, &given.sheet()?) {
            Ok(cues) => got(cues.into_iter().map(|(name, cue)| (name, Value::String(cue))).collect::<Map<String, Value>>()),
            Err(fault) => failed(fault),
        },
        "away" => match given.p.away() {
            Ok(off) => got(off),
            Err(fault) => failed(fault),
        },
        _ => Err(NotAsked(format!("not ported: Performance.{name}"))),
    }
}
