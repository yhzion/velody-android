//! What is asked of the senses, and how they answer.

use base64::{Engine, engine::general_purpose::STANDARD};
use hyper::body::Bytes;
use hyper::header::HeaderMap;
use hyper::{Method, StatusCode};
use serde::de::{Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use velody_logic::py::num;

use super::{Error, Models, SOUNDS};
use crate::local::{BUSY, Failure, NO_ROOM, Route, Site, Size, dumps};

// At most 3 MiB of floats and 4 MiB of base64, even for a list of empty strings.
const WIDTH: usize = 768;
const MAX_TEXTS: usize = 1024;
const MAX_TEXT_BYTES: usize = 64 * 1024;
const ROW_BYTES: usize = size_of::<[f32; WIDTH]>();

const BAD_SIZE: Failure = Failure(StatusCode::BAD_REQUEST, "invalid body size");
const BAD_MEAN: Failure = Failure(StatusCode::BAD_REQUEST, "invalid mean request");
const MODEL: Failure = Failure(StatusCode::INTERNAL_SERVER_ERROR, "model failed");

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        match error {
            // Only fixed protocol messages may leave the worker. An exception can contain the caller's words.
            Error::Bad(message) => {
                let reason = match message.as_str() {
                    "too short" => "too short",
                    "buffer size must be a multiple of element size" => "buffer size must be a multiple of element size",
                    _ => "invalid input",
                };
                Self(StatusCode::BAD_REQUEST, reason)
            }
            Error::NoMemory => NO_ROOM,
            Error::Model => MODEL,
        }
    }
}

#[derive(Deserialize)]
struct Mean {
    #[serde(deserialize_with = "texts")]
    texts: Vec<String>,
    #[serde(default)]
    question: bool,
}

/// Stop while decoding, before a small body can turn into millions of Strings or an unbounded model output.
fn texts<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<String>, D::Error> {
    struct Texts;

    impl<'de> Visitor<'de> for Texts {
        type Value = Vec<String>;

        fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            out.write_str("a bounded list of strings")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut entries: A) -> Result<Self::Value, A::Error> {
            let mut texts = Vec::new();
            while let Some(text) = entries.next_element::<String>()? {
                if texts.len() >= MAX_TEXTS || text.len() > MAX_TEXT_BYTES {
                    return Err(A::Error::custom("text limit exceeded"));
                }
                texts.push(text);
            }
            Ok(texts)
        }
    }

    input.deserialize_seq(Texts)
}

fn mean(models: &mut impl Models, body: &[u8]) -> Result<Bytes, Failure> {
    // Serde also accepts a positional array for a struct; the wire format requires an object.
    let body = std::str::from_utf8(body).map_err(|_invalid| BAD_MEAN)?;
    if !body.trim_ascii_start().starts_with('{') {
        return Err(BAD_MEAN);
    }
    let Mean { texts, question } = serde_json::from_str(body).map_err(|_invalid| BAD_MEAN)?;
    if texts.is_empty() {
        return Ok(Bytes::from_static(br#"{"vectors": ""}"#));
    }
    let expected = texts.len().checked_mul(ROW_BYTES).ok_or(BAD_MEAN)?;
    let values = models.mean(&texts, question)?;
    if size_of_val(values.as_slice()) != expected {
        return Err(MODEL);
    }
    // A row is a multiple of three bytes. Append its base64 without padding or a second matrix-sized buffer.
    let length = base64::encoded_len(expected, true).and_then(|n| n.checked_add(br#"{"vectors": ""}"#.len())).ok_or(MODEL)?;
    let mut encoded = String::new();
    encoded.try_reserve_exact(length).map_err(|_full| BUSY)?;
    encoded.push_str(r#"{"vectors": ""#);
    let mut row = [0; ROW_BYTES];
    for vector in values.as_chunks::<WIDTH>().0 {
        for (value, bytes) in vector.iter().zip(row.as_chunks_mut::<{ size_of::<f32>() }>().0) {
            if !value.is_finite() {
                return Err(MODEL);
            }
            bytes.copy_from_slice(&value.to_le_bytes());
        }
        STANDARD.encode_string(row.as_slice(), &mut encoded);
    }
    encoded.push_str("\"}");
    Ok(encoded.into())
}

fn sound(models: &mut impl Models, body: &[u8]) -> Result<Bytes, Failure> {
    let shares = models.sound(body)?;
    if !shares.iter().all(|share| (0.0..=1.0).contains(share)) {
        return Err(MODEL);
    }
    let scores: Map<_, _> = SOUNDS.into_iter().zip(shares).map(|(key, share)| (key.to_owned(), Value::from(share))).collect();
    Ok(num::json_dumps_object(&scores).into())
}

pub(super) enum Task {
    Mean,
    Sound,
}

/// Both models behind one line of requests.
pub(super) struct Both<M>(pub(super) M);

impl<M: Models> Site for Both<M> {
    type Task = Task;
    const NAME: &'static str = "senses";
    const LONGEST: u64 = 16_000_000;

    fn route(method: &Method, path: &str, _headers: &HeaderMap, alive: bool) -> Result<Route<Task>, Failure> {
        match (method, path.trim_start_matches('/')) {
            (&Method::GET, "health") => Ok(Route::Told(dumps(&json!({"ok": alive, "sounds": SOUNDS})))),
            (&Method::POST, "mean") => Ok(Route::Ask(Task::Mean)),
            (&Method::POST, "sound") => Ok(Route::Ask(Task::Sound)),
            (&Method::GET | &Method::POST, _) => Err(Failure(StatusCode::NOT_FOUND, "")),
            _ => Err(Failure(StatusCode::NOT_IMPLEMENTED, "not implemented")),
        }
    }

    fn unfit(task: &Task, size: Size) -> Failure {
        match (size, task) {
            (Size::Strange, _) => BAD_SIZE,
            (Size::Large, _) => Failure(StatusCode::PAYLOAD_TOO_LARGE, "body too large"),
            (Size::Empty, Task::Sound) => Failure(StatusCode::BAD_REQUEST, "too short"),
            (Size::Empty, Task::Mean) => BAD_MEAN,
        }
    }

    fn answer(&mut self, task: &Task, body: &[u8]) -> Result<Bytes, Failure> {
        match task {
            Task::Mean => mean(&mut self.0, body),
            Task::Sound => sound(&mut self.0, body),
        }
    }
}

#[cfg(test)]
mod tests;
