use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;
use velody_logic::answer::claims::{self, Asked as Question};
use velody_logic::answer::reader::{Json, ObjectReader};
use velody_logic::answer::voice::{Given, Task, Voice};
use velody_logic::answer::{self, Line, Patterns, Turn, Wrong, flow, talk};
use velody_logic::phrases;
use velody_logic::py::{date::DateTime, text as py_text};

static PATTERNS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);

/// A value of the case as the Rust type it has.
pub(crate) fn typed<T: DeserializeOwned>(of: &Value) -> Result<T, NotAsked> {
    T::deserialize(of).map_err(|wrong| NotAsked(wrong.to_string()))
}

/// The argument as the object it is: its fields as the case writes them.
pub(crate) fn object(args: &Args, place: usize, name: &str) -> Result<Map<String, Value>, NotAsked> {
    args.read(place, name, None)
}

/// A value that Python read from a model's text, as the judge reads it.
pub(crate) fn json_of(of: Json) -> Value {
    match of {
        Json::Null => Value::Null,
        Json::Bool(is) => is.into(),
        Json::Int(number) => number.into(),
        Json::Big(number) => number.into(),
        Json::Float(number) => {
            serde_json::Number::from_f64(number).map_or_else(|| json!({"$float": number.to_string().to_lowercase()}), Value::Number)
        }
        Json::Text(text) => text.into(),
        Json::List(items) => items.into_iter().map(json_of).collect(),
        Json::Object(fields) => Value::Object(fields.into_iter().map(|(key, value)| (key, json_of(value))).collect()),
    }
}

/// What is called later, as the judge writes it: the case's `$fn` tag is its name and what it was given.
pub(crate) fn deeds(of: &Value) -> Value {
    match of {
        Value::Object(map) => match map.get("$fn") {
            Some(deed) => deed.clone(),
            None => map.iter().map(|(name, value)| (name.clone(), deeds(value))).collect(),
        },
        Value::Array(items) => items.iter().map(deeds).collect(),
        other => other.clone(),
    }
}

pub(crate) fn field<'v>(of: &'v Map<String, Value>, name: &str) -> Result<&'v Value, NotAsked> {
    of.get(name).ok_or_else(|| NotAsked(format!("the case gives no {name}")))
}

/// The answer and what the call has changed of the arguments at these places.
pub(crate) fn after(said: impl serde::Serialize, changed: impl IntoIterator<Item = (usize, Map<String, Value>)>) -> Asked {
    let changed = changed.into_iter().map(|(place, fields)| (place.to_string(), Value::Object(fields))).collect();
    Ok(Answer::After(value(said)?, changed))
}

pub(crate) fn fields<const N: usize>(of: [(&str, Value); N]) -> Map<String, Value> {
    of.into_iter().map(|(name, value)| (name.to_owned(), value)).collect()
}

/// The dataclass `Question` with what a case gives of it, and Python's defaults for the rest.
pub(crate) fn question(given: Map<String, Value>) -> Map<String, Value> {
    let mut whole = fields([
        ("text", json!("")),
        ("buttons", json!([])),
        ("pressed", json!([])),
        ("does", Value::Null),
        ("waits", json!("action")),
        ("button", json!(false)),
        ("counted", json!(false)),
        ("shown_as", Value::Null),
        ("shown", Value::Null),
        ("quiet", Value::Null),
        ("hushed", json!(false)),
        ("kind", json!("")),
        ("hint", json!("")),
        ("repeated", json!(false)),
        ("say", json!("")),
        ("until", json!(0.0)),
        ("voice", Value::Null),
        ("readings", json!(0)),
        ("read", json!(false)),
        ("heard", json!("")),
        ("told", json!("")),
        ("remake", Value::Null),
        ("refused", Value::Null),
    ]);
    whole.extend(given);
    whole
}

fn asked_question(found: Option<Question>, run: Option<&Value>) -> Result<Value, NotAsked> {
    let Some(found) = found else { return Ok(Value::Null) };
    let mut pressed = vec![Value::Null; found.buttons.len()];
    if let (Some(run), Some(chosen)) = (run, found.does.and_then(|at| pressed.get_mut(at))) {
        chosen.clone_from(run);
    }
    Ok(Value::Object(question(fields([
        ("text", json!(found.text)),
        ("buttons", value(found.buttons)?),
        ("pressed", json!(pressed)),
        ("does", run.cloned().unwrap_or_default()),
    ]))))
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "$event")]
    set: bool,
}

#[derive(Deserialize)]
struct Tasked {
    #[serde(rename = "$task")]
    task: Told,
}

#[derive(Deserialize)]
struct Told {
    #[serde(default)]
    done: bool,
    #[serde(default)]
    cancelled: bool,
    #[serde(default)]
    failed: bool,
    #[serde(default)]
    result: Map<String, Value>,
}

impl Tasked {
    fn task(&self) -> Result<Task, NotAsked> {
        let Told { done, cancelled, failed, result } = &self.task;
        let result = match result.get("$bool") {
            Some(Value::Bool(is)) => Some(*is),
            None if result.is_empty() || result.contains_key("$none") => None,
            _ => return Err(NotAsked("a task that speaks comes to a yes or a no".to_owned())),
        };
        Ok(Task { done: *done, cancelled: *cancelled, failed: *failed, result })
    }
}

#[derive(Deserialize)]
struct Phone {
    transcript: Vec<(String, Line)>,
}

/// `Voice._line`: the phone, what it was given to say, and how often that stood there before.
type Kept = (Option<Phone>, Option<(String, String)>, i64);

/// The fields of a `Voice` that a case gives.
#[derive(Deserialize)]
struct Speaking {
    #[serde(default)]
    said: i64,
    #[serde(default)]
    last: String,
    #[serde(default, rename = "_ready")]
    ready: Vec<String>,
    #[serde(default, rename = "_closed")]
    closed: bool,
    #[serde(rename = "_changed")]
    changed: Option<Event>,
    #[serde(rename = "_task")]
    task: Option<Tasked>,
    #[serde(rename = "_line")]
    line: Option<Kept>,
    actions: Option<Value>,
}

/// A `Voice` of a case: what the rules read of it, and the object it came from.
pub(crate) struct Heard {
    voice: Voice,
    given: Map<String, Value>,
    /// Whether it has what waking the speaker needs.
    wakes: bool,
    /// Whether what `actions.deps` has for making a sound ahead is nothing.
    silent: bool,
}

impl Heard {
    pub(crate) fn read(given: Map<String, Value>) -> Result<Self, NotAsked> {
        let read: Speaking = typed(&Value::Object(given.clone()))?;
        let line = match read.line {
            Some((Some(phone), Some(line), before)) => Some(Given { transcript: phone.transcript, line, before }),
            _ => None,
        };
        let voice = Voice {
            said: read.said,
            last: read.last,
            ready: read.ready,
            closed: read.closed,
            changed: read.changed.as_ref().is_some_and(|event| event.set),
            task: read.task.as_ref().map(Tasked::task).transpose()?,
            line,
        };
        let silent = read.actions.is_some_and(|actions| actions.get("deps") == Some(&Value::Null));
        Ok(Self { voice, given, wakes: read.changed.is_some(), silent })
    }

    fn woken(&self) -> Result<(), NotAsked> {
        if self.wakes { Ok(()) } else { Err(NotAsked("a voice without its event".to_owned())) }
    }

    pub(crate) fn close(&mut self) -> Result<(), NotAsked> {
        self.woken()?;
        self.voice.close();
        Ok(())
    }

    pub(crate) fn discard(&mut self) -> Result<(), NotAsked> {
        self.woken()?;
        self.voice.discard();
        Ok(())
    }

    /// `add`: whether the sentence was taken.
    pub(crate) fn add(&mut self, patterns: &Patterns, sentence: &str) -> Result<bool, NotAsked> {
        let taken = self.voice.add(&patterns.phrases, sentence);
        if taken && (self.voice.task.is_none() || !self.silent) {
            return Err(NotAsked("it starts the task that speaks, or warms the sound: no loop in the kit".to_owned()));
        }
        if taken && !self.wakes {
            return Err(NotAsked("a voice without its event".to_owned()));
        }
        Ok(taken)
    }

    /// The object with what has been done to the voice.
    pub(crate) fn told(mut self) -> Map<String, Value> {
        let voice = self.voice;
        let changes =
            [("said", json!(voice.said)), ("last", json!(voice.last)), ("_ready", json!(voice.ready)), ("_closed", json!(voice.closed))];
        for (name, now) in changes {
            if let Some(was) = self.given.get_mut(name) {
                *was = now;
            }
        }
        if let Some(event) = self.given.get_mut("_changed") {
            *event = json!({"$event": voice.changed});
        }
        self.given
    }
}

/// The steps of the turn of an `Answer`, and the objects as the case writes them.
fn steps(answer: &Map<String, Value>) -> Result<(Turn, Vec<Value>), NotAsked> {
    let turn = field(answer, "turn")?;
    let given = turn.get("steps").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok((typed(turn)?, given))
}

fn template(wrong: Wrong) -> Result<Answer, NotAsked> {
    match wrong {
        Wrong::Template => Ok(Answer::Raises("KeyError")),
        Wrong::Pattern(wrong) => Err(wrong.into()),
    }
}

fn voice(p: &Patterns, name: &str, args: &Args) -> Asked {
    let mut heard = Heard::read(object(args, 0, "self")?)?;
    match name {
        "_spoken" => {
            let line = heard.given.get("_line").and_then(|line| line.get(0)).and_then(|phone| phone.get("transcript"));
            let line = line.and_then(Value::as_array);
            got(heard.voice.spoken().into_iter().filter_map(|at| line?.get(at)).collect::<Vec<_>>())
        }
        "begun" => heard.voice.begun().map_or_else(|| Ok(Answer::Raises("AttributeError")), got),
        "whole" => got(heard.voice.whole()),
        "add" => {
            heard.add(p, &args.read::<String>(1, "sentence", None)?)?;
            after(Value::Null, [(0, heard.told())])
        }
        "close" | "drop" => {
            if name == "close" {
                heard.close()?
            } else {
                heard.discard()?
            }
            after(Value::Null, [(0, heard.told())])
        }
        _ => Err(NotAsked(format!("not ported: Voice.{name}"))),
    }
}

fn flowing(p: &Patterns, name: &str, args: &Args) -> Asked {
    let mine = object(args, 0, "self")?;
    match name {
        "_left_open" => {
            let (turn, given) = steps(&mine)?;
            got(flow::left_open(&turn.steps).into_iter().filter_map(|at| given.get(at)).collect::<Vec<_>>())
        }
        "_ends" => got(flow::ends(&steps(&mine)?.0.steps)),
        "_thinks" => got(flow::thinks(typed(field(&mine, "careful")?)?, &steps(&mine)?.0.steps)),
        "_reads_on" => {
            let turn = steps(&mine)?.0;
            let dropped: Turn = args.read(1, "dropped", None)?;
            got(flow::reads_on(turn.requests, turn.steps.len(), &dropped.template))
        }
        "_talks" => flow::talks(&args.read(1, "step", None)?).map_or_else(template, got),
        "_say_to_mind" => {
            let mut messages: Vec<Value> = typed(field(&mine, "messages")?)?;
            let raw: String = typed(field(&mine, "_raw")?)?;
            let told: String = args.read(1, "text", None)?;
            messages.extend(flow::say_to_mind(&raw, &told).map(|(role, content)| json!({"role": role, "content": content})));
            after(Value::Null, [(0, fields([("messages", json!(messages))]))])
        }
        "_refuse" => {
            let mut given = object(args, 1, "step")?;
            let mut step: Turn = typed(&Value::Object(given.clone()))?;
            let mut heard = Heard::read(typed(field(&given, "voice")?)?)?;
            let mut refusals: Vec<String> = typed(field(&mine, "refusals")?)?;
            flow::refuse(&mut refusals, &mut step, &args.read::<String>(2, "why", None)?);
            heard.close()?;
            given.insert("answered".to_owned(), json!(step.answered));
            given.insert("voice".to_owned(), Value::Object(heard.told()));
            after(Value::Null, [(0, fields([("refusals", json!(refusals))])), (1, given)])
        }
        "_speak" => {
            // a staticmethod that is asked through an `Answer`, so that what it does to the step is seen
            let mut given = object(args, 1, "step")?;
            let mut step: Turn = typed(&Value::Object(given.clone()))?;
            let finished = match flow::speak(p, &mut step) {
                Ok(finished) => finished,
                Err(wrong) => return template(wrong),
            };
            if !finished.is_empty() {
                let mut heard = Heard::read(typed(field(&given, "voice")?)?)?;
                for sentence in &finished {
                    heard.add(p, sentence)?;
                }
                given.insert("voice".to_owned(), Value::Object(heard.told()));
            }
            given.insert("taken".to_owned(), json!(step.taken));
            given.insert("promised".to_owned(), json!(step.promised));
            after(Value::Null, [(1, given)])
        }
        _ => Err(NotAsked(format!("not ported: Answer.{name}"))),
    }
}

fn reader(p: &Patterns, name: &str, args: &Args) -> Asked {
    let given = object(args, 0, "self")?;
    let inside: bool = typed(field(&given, "_inside")?)?;
    match name {
        "inside" => got(inside),
        "feed" => {
            let decoder = field(&given, "_decoder")?;
            if decoder.get("$decoder") != Some(&Value::Bool(false)) {
                return Err(NotAsked("the reader's decoder is the one that takes control characters".to_owned()));
            }
            let Some(mut reader) = ObjectReader::resume(typed(field(&given, "_text")?)?, typed(field(&given, "_at")?)?, inside) else {
                return Err(NotAsked("a place beyond the text".to_owned()));
            };
            let read = reader.feed(p, &args.read::<String>(1, "piece", None)?)?;
            let now = fields([("_text", json!(reader.text())), ("_at", json!(reader.at())), ("_inside", json!(reader.inside()))]);
            let read: Vec<Value> = read.into_iter().map(|(key, value, complete)| json!([key, json_of(value), complete])).collect();
            after(read, [(0, now)])
        }
        _ => Err(NotAsked(format!("not ported: ObjectReader.{name}"))),
    }
}

/// What is on hand, each name with its words; an empty value is one that is not there.
fn on_hand(of: &Map<String, Value>) -> Result<Vec<(&str, &str)>, NotAsked> {
    of.iter()
        .map(|(name, value)| match value {
            Value::String(text) => Ok((name.as_str(), text.as_str())),
            Value::Null => Ok((name.as_str(), "")),
            Value::Array(items) if items.is_empty() => Ok((name.as_str(), "")),
            _ => Err(NotAsked(format!("{name} is no text"))),
        })
        .collect()
}

/// A line that is being spoken (`handover.Said`): how far he has heard it is its own to say, and is added for the rules.
fn said(phrases: &phrases::Patterns, of: &mut Value) {
    match of {
        Value::Array(items) => items.iter_mut().for_each(|item| said(phrases, item)),
        Value::Object(map) => {
            if map.get("$object") != Some(&json!("Said")) {
                return map.values_mut().for_each(|value| said(phrases, value));
            }
            let Some(Value::Object(known)) = map.get_mut("fields") else { return };
            let written = |name: &str| known.get(name).and_then(|value| value.get("$str")).and_then(Value::as_str).unwrap_or_default();
            let share = known.get("share").and_then(|value| value.get("$float")).and_then(Value::as_str);
            let share = share.and_then(|share| share.parse().ok()).unwrap_or(0.0);
            let heard = format!("{} {}", written("before"), phrases.so_far(written("piece"), share));
            let added = [
                ("heard", json!({"$str": py_text::strip(&heard)})),
                ("told", json!({"$str": written("text")})),
                ("given", json!({"$bool": written("before") == written("text")})),
            ];
            known.extend(fields(added));
        }
        _ => {}
    }
}

pub(crate) fn call_line(name: &str, case: &Value) -> Asked {
    let p = PATTERNS.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?;
    let mut case = case.clone();
    said(&p.phrases, &mut case);
    call(name, &Args::from_line(&case))
}

fn call(name: &str, args: &Args) -> Asked {
    let p = PATTERNS.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?;
    if let Some(method) = name.strip_prefix("Voice.") {
        return voice(p, method, args);
    }
    if let Some(method) = name.strip_prefix("Answer.") {
        return flowing(p, method, args);
    }
    if let Some(method) = name.strip_prefix("ObjectReader.") {
        return reader(p, method, args);
    }
    let text = |place, name| args.read::<String>(place, name, None);
    let turn = |place, name| args.read::<Turn>(place, name, None);
    let turns = || args.read::<Vec<(String, Line)>>(0, "turns", None);
    match name {
        "system" => {
            let calendar = args.read(0, "calendar", None)?;
            got(answer::system(calendar).ok_or_else(|| NotAsked("a text that is built in cannot be read".to_owned()))?)
        }
        "as_said" => {
            let line: Line = args.read(0, "line", None)?;
            // what he has heard to its end is handed back as it is, with all that is known of it
            if !line.given {
                return got(talk::as_said(&line));
            }
            let mut known = args.arg(0, "line", None).cloned().unwrap_or_default();
            if let Value::Object(known) = &mut known
                && known.contains_key("before")
            {
                known.retain(|name, _| !["heard", "told", "given"].contains(&name.as_str())); // added by `said`
            }
            got(known)
        }
        "merged" => {
            let lines = talk::merged(&args.read::<Vec<(String, Line)>>(0, "transcript", None)?);
            got(lines
                .into_iter()
                .map(|(role, line)| json!([role, {"text": line.text, "heard": line.heard, "told": line.told}]))
                .collect::<Vec<_>>())
        }
        "history" => got(talk::history(&p.phrases, &turns()?, args.integer(1, "limit", Some(0))?)),
        "as_facts" => {
            let data = args.json_keys()?.arg(0, "data", None).ok_or_else(|| NotAsked("missing argument data".to_owned()))?;
            got(talk::as_facts(data, args.integer(1, "limit", Some(7000))?))
        }
        "situation" => {
            let known = object(args, 1, "on_hand")?;
            let now = DateTime::fromisoformat(&args.now).map_err(|wrong| NotAsked(format!("{wrong:?}")))?;
            got(talk::situation(p, &turn(0, "turn")?, &on_hand(&known)?, now))
        }
        "declines" => got(claims::declines(p, &text(0, "words")?)?),
        "read_question" => {
            let ready: Option<Map<String, Value>> = args.read(1, "ready", Some(None))?;
            let run = ready.as_ref().map(|ready| field(ready, "run")).transpose()?.map(deeds);
            let raw: Value = args.json_keys()?.read(0, "raw", None)?;
            got(asked_question(claims::read_question(p, &raw, run.is_some())?, run.as_ref())?)
        }
        "promises" => got(claims::promises(p, &text(0, "sentence")?)?),
        "weighty" => got(claims::weighty(&text(0, "template")?, &text(1, "heard")?)),
        "turn_over" => got(claims::turn_over(&turn(0, "turn")?, &turn(1, "step")?)),
        "deed" => got(claims::deed(p, &text(0, "sentence")?)?),
        "claims_done" => got(claims::claims_done(p, &text(0, "sentence")?)?),
        "unbacked" => claims::unbacked(p, &turn(0, "step")?, &text(1, "sentence")?).map_or_else(template, got),
        "misstates" => {
            let words = args.read::<String>(2, "words", Some(String::new()))?;
            got(claims::misstates(p, &turn(0, "step")?, &text(1, "sentence")?, &words)?)
        }
        "first_sentence" => got(p.first_sentence(&text(0, "say")?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
