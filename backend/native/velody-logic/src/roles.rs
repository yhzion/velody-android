//! The pure parts of `backend/roles.py`: which model answers for a role, what it is sent, what its answer means line by line,
//! and what follows when it fails. Reading the file of the pools, asking, waiting and the clock are the caller's.

use crate::model_choice::{self, Malformed};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// With effort low it thinks for up to 7 s before its first word, with none it has begun after 0.2 to 1.2.
pub const EAGER: &str = "datamaker/bunker-flash";
/// Stands in where the chosen model is the one that would.
pub const RESERVE: &str = "anthropic/claude-opus-5-6";
/// A model that was silent or refused is asked last for this long, in seconds: he waits for it once, not at every step.
pub const REST_S: f64 = 60.0;
/// One that is busy is asked again after so long, and for so long at most, when nobody is left behind it.
pub const AGAIN_S: f64 = 0.5;
pub const INSISTS_S: f64 = 20.0;
const TIMEOUT_S: f64 = 30.0;
pub const JSON_HINT: &str = "Respond with exactly one JSON object and nothing else. No markdown fences.";

/// One model of a pool in `model_roles.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub thinks_with: Option<String>,
    pub finished_thought: Option<String>,
    pub timeout: Option<f64>,
}

/// No model of a pool gave an answer: what is said, and why each of them did not.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoleError {
    #[serde(skip_serializing, default)]
    pub message: String,
    pub attempts: Vec<String>,
}

/// The first JSON object in a text. Half an emoji (`"\ud83d"`) and `NaN` make it no object here; Python takes both.
pub fn extract_json_object(text: &str) -> Option<Value> {
    text.match_indices('{').find_map(|(at, _)| {
        let mut read = serde_json::Deserializer::from_str(text.get(at..)?);
        Value::deserialize(&mut read).ok().filter(Value::is_object)
    })
}

pub fn skips_thought(entry: &Entry, thinks: bool, refused: &BTreeSet<String>) -> bool {
    entry.finished_thought.as_deref() == Some(&entry.model) && !thinks && !refused.contains(&entry.model)
}

pub fn effort(entry: &Entry, thinks: bool) -> Option<&str> {
    let with = entry.thinks_with.as_deref().filter(|with| thinks && !with.is_empty());
    with.or(entry.reasoning_effort.as_deref())
}

/// An entry as the file writes it: a model, or the slot of the one chosen for it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Written {
    pub slot: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub thinks_with: Option<String>,
    pub finished_thought: Option<String>,
    pub timeout: Option<f64>,
}

/// An entry names no model, or a slot nothing is chosen for.
#[derive(Debug, PartialEq, Eq)]
pub struct NoModel;

/// A pool with the entry of a slot standing for the model chosen for it.
pub fn pool(entries: Vec<Written>, chosen: &BTreeMap<String, String>) -> Result<Vec<Entry>, NoModel> {
    let mut out: Vec<Entry> = Vec::with_capacity(entries.len());
    for Written { slot, model, mut reasoning_effort, mut thinks_with, finished_thought, timeout } in entries {
        let slot = slot.filter(|slot| !slot.is_empty());
        let model = match &slot {
            Some(slot) => {
                let model = chosen.get(slot).ok_or(NoModel)?.clone();
                // only there he waits for the first word
                if slot == "mind" && model == EAGER && reasoning_effort.as_deref() == Some("low") {
                    (reasoning_effort, thinks_with) = (Some("none".to_owned()), Some("low".to_owned()));
                }
                model
            }
            None => {
                let model = model.ok_or(NoModel)?;
                // the chosen model cannot stand in for itself, and this one does not take "none"
                if out.iter().any(|one| one.model == model) {
                    if reasoning_effort.as_deref() == Some("none") {
                        reasoning_effort = Some("low".to_owned());
                    }
                    RESERVE.to_owned()
                } else {
                    model
                }
            }
        };
        out.push(Entry { model, reasoning_effort, thinks_with, finished_thought, timeout });
    }
    Ok(out)
}

/// The order in which the entries are asked: those that rest come last. `resting`: until when a model rests.
pub fn line_up<'a>(entries: &'a [Entry], resting: &BTreeMap<String, f64>, now: f64) -> Vec<&'a Entry> {
    let mut line: Vec<&Entry> = entries.iter().collect();
    line.sort_by_key(|entry| resting.get(&entry.model).is_some_and(|until| *until > now));
    line
}

/// Whether a model that turned a request away is asked once more, after a moment (`AGAIN_S`). GLM serves a handful of an
/// account's requests at a time and refuses the others within a tenth of a second: no reason to leave him without an answer
/// when everybody behind it is away as well. `behind`: until when each of those rests.
pub fn asks_again(code: Option<i64>, timeout: Option<f64>, behind: impl IntoIterator<Item = f64>, since: f64, now: f64) -> bool {
    let timeout = timeout.unwrap_or(TIMEOUT_S);
    let patience = if INSISTS_S < timeout { INSISTS_S } else { timeout };
    code == Some(429) && now + AGAIN_S <= since + patience && behind.into_iter().all(|until| until > now)
}

/// Why an attempt failed.
#[derive(Debug)]
pub enum Failure {
    Http(i64),
    Timeout,
    /// No connection, for this reason.
    Network(String),
    /// What the server sent is not what a model answers.
    Malformed,
    /// Anything else, by the name of its kind and its words.
    Other(String, String),
}

impl Failure {
    pub fn reason(&self) -> String {
        let short = |words: &str| words.chars().take(120).collect::<String>();
        match self {
            Failure::Http(code) => format!("HTTP {code}"),
            Failure::Timeout => "timeout".to_owned(),
            Failure::Network(why) => format!("network error: {}", short(why)),
            Failure::Malformed => "malformed response".to_owned(),
            Failure::Other(kind, words) => format!("{kind}: {}", short(words)),
        }
    }

    /// Whether it is the request that was wrong, and not the model.
    pub fn wrong_request(&self) -> bool {
        matches!(self, Failure::Http(400 | 422))
    }
}

/// What a model is sent for an answer as it is written. `refused`: it has turned this effort away before.
pub fn payload(
    entry: &Entry,
    messages: Vec<Value>,
    max_tokens: i64,
    thinks: bool,
    refused: bool,
    refused_thoughts: &BTreeSet<String>,
) -> Result<Map<String, Value>, Malformed> {
    let effort = effort(entry, thinks).filter(|effort| !effort.is_empty() && !refused);
    let mut messages = messages;
    if skips_thought(entry, thinks, refused_thoughts) {
        messages.push(model_choice::finished_thought());
    }
    // Left to itself a model may think at length.
    let thinks_at_all = entry.reasoning_effort.as_ref().is_some_and(|own| !own.is_empty());
    let room = if thinks_at_all { model_choice::headroom(effort.unwrap_or("high")) } else { 0 };
    let mut payload = Map::new();
    payload.insert("model".to_owned(), json!(entry.model));
    payload.insert("messages".to_owned(), Value::Array(messages));
    payload.insert("max_tokens".to_owned(), json!(max_tokens.saturating_add(room)));
    payload.insert("stream".to_owned(), json!(true));
    if let Some(effort) = effort {
        payload.insert("reasoning_effort".to_owned(), json!(effort));
    }
    model_choice::shaped(payload)
}

/// What a line of an answer means.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Nothing,
    /// The next piece of the answer; "" while the model has only been thinking.
    Piece(String),
    /// The answer is complete.
    Done,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Broken {
    /// No word of the answer by the deadline.
    StillThinking,
    Malformed,
    /// The answer ran into the token limit.
    TooLong,
    /// The connection ended before the answer.
    Ended,
}

/// The answer of one model while it is read.
#[derive(Debug, Default)]
pub struct Reading {
    pub written: bool,
    finished: bool,
}

impl Reading {
    /// Takes a line as the server sent it. `late`: the deadline for the first word has passed.
    pub fn line(&mut self, line: &[u8], late: bool) -> Result<Line, Broken> {
        let line = line.trim_ascii();
        let Some(data) = line.strip_prefix(b"data:") else {
            // a server that only keeps the line open
            if line.is_empty() {
                return Ok(Line::Nothing);
            }
            return if !self.written && late { Err(Broken::StillThinking) } else { Ok(Line::Piece(String::new())) };
        };
        let data = data.trim_ascii();
        if data == b"[DONE]" {
            return Ok(Line::Done);
        }
        let event: Value = serde_json::from_slice(data).map_err(|_wrong| Broken::Malformed)?;
        if !event.is_object() || event.get("error").is_some_and(crate::py::value::truthy) {
            return Err(Broken::Malformed);
        }
        // what Python would fall over, for it is shaped as no model's answer
        let choice = match event.get("choices").filter(|choices| crate::py::value::truthy(choices)) {
            None => None,
            Some(Value::Array(choices)) => choices.first(),
            Some(_) => return Err(Broken::Malformed),
        };
        if choice.is_some_and(|choice| !choice.is_object() || choice.get("delta").is_some_and(|delta| !delta.is_object())) {
            return Err(Broken::Malformed);
        }
        let why = choice.and_then(|choice| choice.get("finish_reason")).filter(|why| crate::py::value::truthy(why));
        if why.and_then(Value::as_str) == Some("length") {
            return Err(Broken::TooLong);
        }
        self.finished |= why.is_some();
        let said = match choice.and_then(|choice| choice.get("delta")).and_then(|delta| delta.get("content")) {
            Some(Value::String(said)) => said.clone(),
            Some(other) if crate::py::value::truthy(other) => return Err(Broken::Malformed),
            _ => String::new(),
        };
        self.written |= !said.is_empty();
        if !self.written && late { Err(Broken::StillThinking) } else { Ok(Line::Piece(said)) }
    }

    /// The lines have ended without `[DONE]`.
    pub fn end(&self) -> Result<(), Broken> {
        if self.finished { Ok(()) } else { Err(Broken::Ended) }
    }
}

/// What follows a failed attempt at an answer as it is written.
#[derive(Debug, PartialEq, Eq)]
pub enum Then {
    /// Half an answer may already have been spoken: nothing more is asked.
    Stop,
    /// The same model again, without the finished thought.
    WithoutThought,
    /// The same model again, without the effort, which is kept as refused.
    WithoutEffort,
    NextModel,
}

/// `without`: the finished thought has been left out already. `skips`: the entry would send it. `effort`: the effort asked for,
/// unless it is known as refused.
pub fn then(written: bool, wrong_request: bool, without: bool, skips: bool, effort: Option<&str>) -> Then {
    if written {
        Then::Stop
    } else if wrong_request && !without && skips {
        Then::WithoutThought
    } else if wrong_request && effort.is_some_and(|effort| !effort.is_empty()) {
        Then::WithoutEffort
    } else {
        Then::NextModel
    }
}

/// What of a whole answer is taken: `Err` says why it is none.
pub fn answer_of(said: &str, json_mode: bool) -> Result<String, &'static str> {
    if said.is_empty() {
        return Err("empty content");
    }
    if !json_mode {
        return Ok(said.to_owned());
    }
    let object = extract_json_object(said).ok_or("invalid json")?;
    Ok(crate::py::num::json_dumps(&object, false, false, false))
}

#[cfg(test)]
mod tests {
    use super::{Broken, Entry, Failure, Line, Reading, Then, Written, answer_of, line_up, payload, pool, then};
    use std::collections::{BTreeMap, BTreeSet};

    fn written(slot: &str, model: &str, effort: &str) -> Written {
        let some = |words: &str| (!words.is_empty()).then(|| words.to_owned());
        Written { slot: some(slot), model: some(model), reasoning_effort: some(effort), ..Written::default() }
    }

    // These read the pools' file or what a server sends, which no case can hand to Python.
    #[test]
    fn a_slot_stands_for_the_chosen_model_and_the_eager_one_does_not_think_first() {
        let chosen = BTreeMap::from([("mind".to_owned(), super::EAGER.to_owned())]);
        let entries = vec![written("mind", "", "low"), written("", super::EAGER, "none"), written("", "b", "high")];
        let pool = pool(entries, &chosen).unwrap_or_default();
        let said: Vec<(&str, Option<&str>)> = pool.iter().map(|e| (e.model.as_str(), e.reasoning_effort.as_deref())).collect();
        assert_eq!(said, [(super::EAGER, Some("none")), (super::RESERVE, Some("low")), ("b", Some("high"))]);
        assert_eq!(pool.first().and_then(|e| e.thinks_with.as_deref()), Some("low"));
        let resting = BTreeMap::from([(super::EAGER.to_owned(), 9.0)]);
        let order: Vec<&str> = line_up(&pool, &resting, 1.0).into_iter().map(|e: &Entry| e.model.as_str()).collect();
        assert_eq!(order, [super::RESERVE, "b", super::EAGER]);
    }

    #[test]
    fn the_flash_model_is_not_asked_for_a_little_thought() {
        let file: BTreeMap<String, Vec<Written>> = serde_json::from_str(include_str!("../../../model_roles.json")).unwrap_or_default();
        let flash = super::model_choice::DMVM_FLASH;
        assert!(!file.is_empty(), "the model pools could not be read");
        let chosen = ["mind", "lesson", "speech"].map(|slot| (slot.to_owned(), "primary".to_owned())).into();
        for (name, entries) in file {
            let entries = pool(entries, &chosen).unwrap_or_default();
            let asked = entries.iter().find(|one| one.model == flash);
            let effort = match name.as_str() {
                "deep" => "high",
                "hard" => "xhigh",
                _ => "none",
            };
            let request = asked.and_then(|entry| payload(entry, Vec::new(), 600, false, false, &BTreeSet::new()).ok());
            let sent = request.as_ref().and_then(|p| p.get("reasoning_effort")).and_then(serde_json::Value::as_str);
            assert_eq!(sent, Some(effort), "flash stand-in for {name}");
        }
        let notes = super::model_choice::named("notes").map(|role| role.effort);
        assert_eq!(notes, Some("none"), "summaries are asked with thinking");
    }

    #[test]
    fn an_effort_refused_is_left_out_but_its_room_stays() {
        let entry = Entry {
            model: "m".into(),
            reasoning_effort: Some("low".into()),
            thinks_with: None,
            finished_thought: Some("m".into()),
            timeout: None,
        };
        let sent = payload(&entry, Vec::new(), 100, false, true, &BTreeSet::new()).unwrap_or_default();
        assert_eq!(sent.get("reasoning_effort"), None);
        assert_eq!(sent.get("messages").and_then(|m| m.as_array()).map(Vec::len), Some(1));
        assert_eq!(sent.get("max_tokens").and_then(serde_json::Value::as_i64), Some(100 + super::model_choice::headroom("high")));
    }

    #[test]
    fn an_answer_is_read_line_by_line_and_must_be_finished() {
        let mut reading = Reading::default();
        assert_eq!(reading.line(b": keep", false), Ok(Line::Piece(String::new())));
        assert_eq!(reading.line(b"  ", true), Ok(Line::Nothing));
        assert_eq!(reading.line(br#"data: {"choices": [{"delta": {}}]}"#, true), Err(Broken::StillThinking));
        assert_eq!(reading.line(br#"data: {"choices": [{"delta": {"content": "a"}}]}"#, true), Ok(Line::Piece("a".into())));
        assert_eq!(reading.end(), Err(Broken::Ended));
        assert_eq!(reading.line(br#"data: {"choices": [{"finish_reason": "stop"}]}"#, true), Ok(Line::Piece(String::new())));
        assert_eq!((reading.end(), reading.line(b"data: [DONE]", true)), (Ok(()), Ok(Line::Done)));
        assert_eq!(reading.line(br#"data: {"choices": [{"finish_reason": "length"}]}"#, false), Err(Broken::TooLong));
        assert_eq!(reading.line(br#"data: {"error": "x"}"#, false), Err(Broken::Malformed));
        assert_eq!(reading.line(br#"data: {"choices": [{"delta": null}]}"#, false), Err(Broken::Malformed));
        assert_eq!(reading.line(br#"data: {"choices": [{"delta": {"content": 5}}]}"#, false), Err(Broken::Malformed));
        assert_eq!(reading.line(br#"data: {"choices": []}"#, false), Ok(Line::Piece(String::new())));
    }

    #[test]
    fn a_refusal_is_tried_again_only_while_nothing_has_been_said() {
        assert_eq!(then(true, true, false, true, Some("low")), Then::Stop);
        assert_eq!(then(false, true, false, true, Some("low")), Then::WithoutThought);
        assert_eq!(then(false, true, true, true, Some("low")), Then::WithoutEffort);
        assert_eq!(then(false, false, false, true, Some("low")), Then::NextModel);
        assert!(Failure::Http(422).wrong_request() && !Failure::Timeout.wrong_request());
        assert_eq!(Failure::Other("KeyError".into(), "x".into()).reason(), "KeyError: x");
        assert_eq!(answer_of("so {\"a\":1}.", true).as_deref(), Ok("{\"a\": 1}"));
        assert_eq!((answer_of("", false), answer_of("[1]", true)), (Err("empty content"), Err("invalid json")));
    }
}
