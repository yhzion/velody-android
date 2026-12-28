//! The rules of `backend/stage_link.py`, the gateway's line to the stage server: what is said on it, and what becomes of a
//! message that waits for it. The socket, the event loop, the clock (`now`, seconds of one that only goes on) and the new
//! ids are the caller's.
//!
//! Everything sent is fire and forget: a stage that is down or slow never delays speech. What was asked for while the line
//! was down is sent if it is still fresh, since a screen that answers an old question is worse than none.

use crate::py::{num, value};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{HashSet, VecDeque};

/// How long a message waits for the line to come back, in seconds.
pub const FRESH_S: f64 = 5.0;
pub const RETRY_S: f64 = 1.0;
pub const KEPT_LOOKUPS: usize = 64;
pub const MAX_OUTBOX: usize = 128;

/// A message to the stage, as it goes over the line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Show {
        id: String,
        device: String,
        ask: String,
        location: Value,
        #[serde(flatten)]
        what: Showing,
    },
    Begin {
        id: String,
    },
    Saying {
        id: String,
        #[serde(flatten)]
        sound: Sound,
    },
    /// A question of the gateway that waits for him, or that it is over, as the gateway writes it.
    Question {
        device: String,
        id: String,
        #[serde(flatten)]
        rest: Map<String, Value>,
    },
    /// What he has answered to the question in sentence `n`.
    Answered {
        id: String,
        n: i64,
        said: String,
    },
    Speech {
        id: String,
        #[serde(flatten)]
        speech: Speech,
    },
    Facts {
        id: String,
        data: Value,
        private: bool,
    },
    Outside {
        device: String,
        location: Option<Value>,
    },
    Perform {
        device: String,
        track: Value,
    },
    Prepare {
        device: String,
        track: Value,
    },
    Scout {
        tracks: Vec<Map<String, Value>>,
    },
    Dance {
        id: String,
        track: Map<String, Value>,
    },
    Lyrics {
        track: Value,
    },
    Wish {
        id: String,
        device: String,
        wish: Value,
    },
    Support {
        device: String,
        state: Value,
    },
    Queue {
        device: String,
        jobs: Vec<Value>,
    },
    Card {
        device: String,
        card: Value,
    },
    CardAway {
        device: String,
        id: String,
    },
    Navigation {
        device: String,
        #[serde(flatten)]
        way: Map<String, Value>,
    },
    Clear {
        device: String,
        anew: bool,
        song: bool,
    },
}

/// An answer to be put on the screen, or a lesson to be prepared.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Showing {
    Answer { data: Option<Value>, look_up: bool, choices: Vec<Value>, optional: bool, private: bool, guests: bool },
    Lesson { lesson: bool, wait: String, kept: String, before: String },
}

/// The characters `from` to `to` of sentence `n` sound in `wait` s, for `lasts` s; or she does not go on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Sound {
    Part { n: i64, from: i64, to: i64, wait: f64, lasts: f64 },
    Over { done: bool },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Speech {
    To { device: String, to: String, occasion: String },
    Thought { thought: String },
}

impl Message {
    pub fn saying(id: String, n: i64, from: i64, to: i64, wait: f64, lasts: f64) -> Self {
        let rounded = |seconds| num::round_to(seconds, 3).unwrap_or(seconds);
        let sound = Sound::Part { n, from, to, wait: rounded(wait), lasts: rounded(lasts) };
        Message::Saying { id, sound }
    }

    fn device(&self) -> Option<&str> {
        match self {
            Message::Show { device, .. }
            | Message::Outside { device, .. }
            | Message::Perform { device, .. }
            | Message::Prepare { device, .. }
            | Message::Wish { device, .. }
            | Message::Support { device, .. }
            | Message::Queue { device, .. }
            | Message::Card { device, .. }
            | Message::CardAway { device, .. }
            | Message::Navigation { device, .. }
            | Message::Question { device, .. }
            | Message::Clear { device, .. }
            | Message::Speech { speech: Speech::To { device, .. }, .. } => Some(device),
            _ => None,
        }
    }

    /// The id under which somebody may wait for an answer to it.
    pub fn id(&self) -> Option<&str> {
        match self {
            Message::Show { id, .. }
            | Message::Begin { id }
            | Message::Saying { id, .. }
            | Message::Answered { id, .. }
            | Message::Speech { id, .. }
            | Message::Facts { id, .. }
            | Message::Dance { id, .. }
            | Message::Wish { id, .. }
            | Message::Question { id, .. }
            | Message::CardAway { id, .. } => Some(id),
            _ => None,
        }
    }

    /// Whether `old`, still waiting while the line is down, is of no use once this one is said: only the latest of its kind
    /// counts, and a cleared screen has no use for a performance, unless a song goes on.
    fn replaces(&self, old: &Message) -> bool {
        self.device() == old.device()
            && matches!(
                (self, old),
                (Message::Clear { song: false, .. }, Message::Perform { .. } | Message::Prepare { .. })
                    | (Message::Perform { .. }, Message::Perform { .. })
                    | (Message::Queue { .. }, Message::Queue { .. })
                    | (Message::Support { .. }, Message::Support { .. })
                    | (Message::Outside { .. }, Message::Outside { .. })
            )
    }
}

/// The place as it goes with a request, `None` where none is known. `Err`: it lacks `lat` or `lon`.
pub fn place<'a>(location: Option<&Map<String, Value>>) -> Result<Value, &'a str> {
    let Some(location) = location.filter(|location| !location.is_empty()) else {
        return Ok(Value::Null);
    };
    let of = |name: &'a str| location.get(name).ok_or(name);
    Ok(json!({"lat": of("lat")?, "lon": of("lon")?}))
}

/// Only the neighbourhood is needed for the resting sky. The exact fix is never forwarded to the page.
pub fn neighbourhood(location: Option<&Map<String, Value>>) -> Option<Value> {
    // Python counts True and False as the numbers 1 and 0.
    let near = |name, most: f64| {
        let number = match location?.get(name)? {
            Value::Bool(flag) => f64::from(u8::from(*flag)),
            other => other.as_f64()?,
        };
        (-most..=most).contains(&number).then(|| num::round_to(number, 2).ok())?
    };
    Some(json!({"lat": near("lat", 90.0)?, "lon": near("lon", 180.0)?}))
}

/// What of a track is needed to look for its dance.
pub fn short(track: &Map<String, Value>) -> Map<String, Value> {
    ["id", "title", "artist", "duration_ms"]
        .into_iter()
        .map(|name| (name.to_owned(), track.get(name).cloned().unwrap_or_default()))
        .collect()
}

/// What the stage has of the dance of a song: "known", "new", "failed", or "" when it has not said.
pub fn dance(found: Option<&Value>) -> String {
    let said = found.and_then(|found| found.get("dance")).filter(|said| value::truthy(said));
    said.map(value::str).unwrap_or_default()
}

/// What of a wish cannot be done; `None` when the stage does not answer.
pub fn cannot(found: Option<&Value>) -> Option<Value> {
    let cannot = found?.get("cannot").filter(|cannot| value::truthy(cannot));
    Some(cannot.cloned().unwrap_or_else(|| json!([])))
}

/// Who waits for facts, the longest first, and what has been found for them.
#[derive(Debug, Default)]
pub struct Lookups(pub Vec<(String, Option<Value>)>);

impl Lookups {
    /// Somebody waits for `moment` from now on. Only so many are kept: the ones that waited longest hear that there is nothing.
    pub fn open(&mut self, moment: String) {
        while self.0.len() >= KEPT_LOOKUPS {
            self.0.remove(0);
        }
        self.0.push((moment, None));
    }

    /// The facts for `moment`, `None`: there will be none, and nobody waits for it any more. A first answer stands.
    pub fn settle(&mut self, moment: &str, data: Option<Value>) {
        let Some(at) = self.0.iter().position(|(one, _)| one == moment) else {
            return;
        };
        if data.is_none() {
            self.0.remove(at);
        } else if let Some((_, found @ None)) = self.0.get_mut(at) {
            *found = data;
        }
    }
}

/// What waits for the line, and since when.
#[derive(Debug, Default)]
pub struct Outbox(pub VecDeque<(f64, Message)>);

impl Outbox {
    /// Takes `message` in. What has waited too long, or is too much, goes, and nobody is to wait for it any more.
    pub fn send(&mut self, now: f64, connected: bool, message: Message, lookups: &mut Lookups) {
        if !connected {
            self.0.retain(|(_, old)| !message.replaces(old));
        }
        while self.0.front().is_some_and(|(at, _)| now - at >= FRESH_S || self.0.len() >= MAX_OUTBOX) {
            if let Some(moment) = self.0.pop_front().as_ref().and_then(|(_, old)| old.id()) {
                lookups.settle(moment, None);
            }
        }
        self.0.push_back((now, message));
    }

    /// The next to be written, and whether it is still to be said. It stays until `written`, so that a line that breaks keeps it.
    pub fn next(&self, now: f64) -> Option<(&Message, bool)> {
        self.0.front().map(|(at, message)| (message, now - at < FRESH_S))
    }

    pub fn written(&mut self) {
        self.0.pop_front();
    }

    /// The line has dropped, and the stage forgets its work with it: whoever waits for facts that are not asked for again
    /// must look elsewhere.
    pub fn lost(&mut self, now: f64, lookups: &mut Lookups) {
        let mut waiting: HashSet<String> = self.0.iter().filter_map(|(_, message)| message.id().map(str::to_owned)).collect();
        while self.0.front().is_some_and(|(at, _)| now - at > FRESH_S) {
            if let Some(moment) = self.0.pop_front().as_ref().and_then(|(_, old)| old.id()) {
                waiting.remove(moment);
            }
        }
        lookups.0.retain(|(moment, _)| waiting.contains(moment));
    }
}

/// What the stage says by itself.
#[derive(Debug, PartialEq)]
pub enum Received {
    /// The facts for `id`; an empty object when there are none to find.
    Facts {
        id: String,
        data: Value,
    },
    Song {
        device: String,
        track: Value,
    },
    /// The sentences of a lesson, news of its making, and what he touches on the board.
    Lesson(Value),
    Sing {
        device: String,
        message: Value,
    },
    Support {
        device: String,
        message: Value,
    },
    Next {
        device: String,
        asks: Vec<String>,
    },
}

/// The line brought something no message is: the reader ends, and the line is opened anew.
#[derive(Debug, PartialEq, Eq)]
pub struct Broken;

/// What a line of text from the stage means; `None`: nothing for us.
pub fn received(raw: &str) -> Result<Option<Received>, Broken> {
    let Ok(message) = serde_json::from_str::<Value>(raw) else {
        return Ok(None);
    };
    if !message.is_object() {
        return Err(Broken);
    }
    let truthy = |name| message.get(name).filter(|one| value::truthy(one));
    let device = || truthy("device").map(value::str).unwrap_or_default();
    Ok(Some(match message.get("type").and_then(Value::as_str).unwrap_or("") {
        "facts" => {
            let id = value::str(message.get("id").unwrap_or(&Value::Null));
            let data = truthy("data").filter(|_| truthy("empty").is_none()).cloned();
            Received::Facts { id, data: data.unwrap_or_else(|| json!({})) }
        }
        "song" => Received::Song { device: device(), track: message.get("track").ok_or(Broken)?.clone() },
        "lesson" | "steer" => Received::Lesson(message),
        "sing" => Received::Sing { device: device(), message },
        "support" => Received::Support { device: device(), message },
        "next" => {
            let asks = match truthy("asks") {
                None => Vec::new(),
                Some(Value::Array(asks)) => asks.iter().map(value::str).collect(),
                Some(Value::String(asks)) => asks.chars().map(String::from).collect(),
                Some(Value::Object(asks)) => asks.keys().cloned().collect(),
                Some(_) => return Err(Broken),
            };
            Received::Next { device: device(), asks }
        }
        _ => return Ok(None),
    }))
}

#[cfg(test)]
mod tests {
    use super::{Lookups, Message, Outbox, Received, Showing, cannot, dance, place, received};
    use serde_json::{Value, json};

    fn clear(device: &str, song: bool) -> Message {
        Message::Clear { device: device.to_owned(), anew: false, song }
    }

    fn perform(device: &str) -> Message {
        Message::Perform { device: device.to_owned(), track: Value::Null }
    }

    // Python builds a new queue where it takes something out, which no case can write down, and the ids it makes are random:
    // both are judged here.
    #[test]
    fn what_a_newer_message_makes_useless_is_dropped_only_while_the_line_is_down() {
        let (mut outbox, mut lookups) = (Outbox::default(), Lookups::default());
        for message in [perform("a"), perform("b"), clear("a", true)] {
            outbox.send(1.0, false, message, &mut lookups);
        }
        assert_eq!(outbox.0.len(), 3);
        outbox.send(1.0, false, clear("a", false), &mut lookups);
        outbox.send(1.0, false, perform("b"), &mut lookups);
        outbox.send(1.0, true, perform("b"), &mut lookups);
        let said: Vec<&Message> = outbox.0.iter().map(|(_, message)| message).collect();
        assert_eq!(said, [&clear("a", true), &clear("a", false), &perform("b"), &perform("b")]);
    }

    #[test]
    fn who_waits_for_a_message_that_is_dropped_hears_that_there_is_nothing() {
        let (mut outbox, mut lookups) = (Outbox::default(), Lookups::default());
        for n in 0..66 {
            lookups.open(n.to_string());
        }
        assert_eq!((lookups.0.len(), lookups.0.first().map(|(id, _)| id.as_str())), (64, Some("2")));
        outbox.send(0.0, false, Message::Begin { id: "2".to_owned() }, &mut lookups);
        outbox.send(4.0, false, Message::Begin { id: "3".to_owned() }, &mut lookups);
        outbox.send(5.0, false, Message::Begin { id: "4".to_owned() }, &mut lookups);
        assert_eq!((outbox.0.len(), lookups.0.len()), (2, 63));
        assert_eq!(outbox.next(9.0).map(|(_, fresh)| fresh), Some(false));
        outbox.lost(9.5, &mut lookups);
        assert_eq!((outbox.0.len(), lookups.0), (1, vec![("4".to_owned(), None)]));
    }

    #[test]
    fn a_line_from_the_stage_is_read_and_what_it_found_is_told() {
        let facts = |raw| match received(raw) {
            Ok(Some(Received::Facts { id, data })) => Some((id, data)),
            _ => None,
        };
        assert_eq!(facts(r#"{"type": "facts", "id": 7, "data": {"a": 1}, "empty": 1}"#), Some(("7".to_owned(), json!({}))));
        assert_eq!(received("no json"), Ok(None));
        assert_eq!(received("[]"), Err(super::Broken));
        let next = received(r#"{"type": "next", "asks": ["하나", 2]}"#);
        assert_eq!(next, Ok(Some(Received::Next { device: String::new(), asks: vec!["하나".to_owned(), "2".to_owned()] })));
        assert_eq!((dance(Some(&json!({"dance": "new"}))), dance(None)), ("new".to_owned(), String::new()));
        assert_eq!((cannot(Some(&json!({}))), cannot(None)), (Some(json!([])), None));
    }

    #[test]
    fn a_request_is_shown_with_its_place_and_reads_back_as_written() {
        let at = json!({"lat": 1, "lon": 2, "accuracy": 3});
        assert_eq!(place(at.as_object()), Ok(json!({"lat": 1, "lon": 2})));
        assert_eq!(place(json!({"lat": 1}).as_object()), Err("lon"));
        let what = Showing::Lesson { lesson: true, wait: "w".to_owned(), kept: String::new(), before: String::new() };
        let shown = Message::Show { id: "i".to_owned(), device: "d".to_owned(), ask: "a".to_owned(), location: Value::Null, what };
        let written = serde_json::to_value(&shown).unwrap_or_default();
        assert_eq!(
            written,
            json!({"type": "show", "id": "i", "device": "d", "ask": "a", "location": null, "lesson": true, "wait": "w", "kept": "", "before": ""})
        );
        assert_eq!(serde_json::from_value::<Message>(written).ok(), Some(shown));
    }
}
