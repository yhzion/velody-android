//! Asking the model of this house that sees (`backend/stage/dance_judge.py`). Nothing of this leaves the machine. When the model
//! does not answer the measures decide. The measures and the reading of the answer are `velody_logic::dance_judge`.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use std::time::Instant;
use velody_logic::dance_judge::{PICK, picked};
pub use velody_logic::dance_judge::{Picked, measured, unfit};
use velody_logic::py::raised::Raised;
use velody_logic::py::{num, value};
use velody_logic::sys;
use velody_out::net::{Decode, Headers, HttpReq, HttpValue, Method, OutError, http};

/// Tokens, most of them for its thoughts: without an end to them there is no answer.
pub const ROOM: u32 = 8000;
pub const PATIENCE_S: f64 = 90.0;

/// Where the model listens and which it is.
pub struct Judge {
    pub url: String,
    pub model: String,
    /// Seconds that nothing may come ([`PATIENCE_S`]).
    pub patience_s: f64,
}

impl Judge {
    /// From `VELODY_JUDGE_URL` and `VELODY_JUDGE`.
    #[must_use]
    pub fn from_env() -> Judge {
        let of = |name, or: &str| sys::env_var(name).unwrap_or_else(|_unset| or.to_owned());
        Judge {
            url: of("VELODY_JUDGE_URL", "http://127.0.0.1:8101/v1/chat/completions"),
            model: of("VELODY_JUDGE", "dmvm-flash"),
            patience_s: PATIENCE_S,
        }
    }

    /// The model's `content` as returned, or "" for a missing or false value. Only text readers require a string.
    ///
    /// # Errors
    /// Where the Python raises: an answer of another shape, or one that was cut off.
    pub async fn ask(&self, system: &str, content: Value, effort: &str) -> Result<Value, Raised> {
        let asked = json!({"model": self.model, "max_tokens": ROOM, "reasoning_effort": effort,
            "messages": [{"role": "system", "content": system}, {"role": "user", "content": content}]});
        let mut headers = Headers::default();
        headers.set("Content-Type", "application/json");
        let request = HttpReq {
            url: self.url.clone().into(),
            method: Method::Post,
            headers,
            body: Some(num::json_dumps(&asked, true, false, false).into_bytes()),
            timeout_s: self.patience_s,
            decode: Decode::Raw,
            ..HttpReq::default()
        };
        let began = Instant::now();
        let why = match http(request).await {
            Ok(answer) => match answer.value {
                // `json.load` of bytes skips a byte order mark.
                HttpValue::Raw(bytes) => match serde_json::from_slice::<Value>(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)) {
                    Ok(mut answer) => match said(&mut answer)? {
                        Ok(said) => {
                            tracing::info!("{} answered in {:.1} s", self.model, began.elapsed().as_secs_f64());
                            return Ok(said);
                        }
                        Err(missing) => missing.to_owned(),
                    },
                    Err(_why) => "no JSON".to_owned(),
                },
                HttpValue::Json(_) | HttpValue::Text(_) => "no JSON".to_owned(),
            },
            // `http.client.IncompleteRead` is no `OSError`: the Python does not catch it.
            Err(wrong) if wrong.body_cut() => return Err(Raised::Python("IncompleteRead")),
            Err(OutError::HttpStatus { status, .. }) => format!("HTTP Error {status}"),
            Err(wrong) => wrong.to_string(),
        };
        tracing::warn!("{} does not answer: {}", self.model, why.chars().take(160).collect::<String>());
        Ok(Value::from(""))
    }

    /// Ask for an answer to read with a regular expression.
    ///
    /// # Errors
    /// As [`Judge::ask`], or `TypeError` if the answer is not text.
    pub async fn ask_text(&self, system: &str, content: Value, effort: &str) -> Result<String, Raised> {
        let Value::String(text) = self.ask(system, content, effort).await? else { return Err(Raised::Python("TypeError")) };
        Ok(text)
    }

    /// What the model thinks of (title, what was measured) of every video, in the order given; `None` when it says nothing.
    ///
    /// # Errors
    /// As [`Judge::ask_text`].
    pub async fn pick(&self, song: &str, videos: &[(String, String)], sheets: &[Vec<u8>]) -> Result<Option<Vec<Option<Picked>>>, Raised> {
        let mut content = vec![json!({"type": "text", "text": format!("The song: {song}")})];
        for (k, ((title, about), sheet)) in videos.iter().zip(sheets).enumerate() {
            content.push(json!({"type": "text", "text": format!("Video {}: {title}\n{about}", k.saturating_add(1))}));
            content.push(picture(sheet, "jpeg"));
        }
        let said = self.ask_text(PICK, Value::Array(content), "low").await?;
        picked(&said, videos.len())
    }
}

/// `answer["choices"][0]["message"].get("content") or ""`. The outer error escapes Python's `ask`, the inner one is logged.
fn said(answer: &mut Value) -> Result<Result<Value, &'static str>, Raised> {
    let type_error = Raised::Python("TypeError");
    let first = match answer {
        Value::Object(answer) => match answer.get_mut("choices") {
            None => return Ok(Err("'choices'")),
            Some(Value::Array(choices)) => match choices.first_mut() {
                None => return Ok(Err("list index out of range")),
                Some(first) => first,
            },
            Some(Value::Object(_)) => return Ok(Err("0")),
            Some(Value::String(choices)) => {
                return if choices.is_empty() { Ok(Err("string index out of range")) } else { Err(type_error) };
            }
            Some(Value::Null | Value::Bool(_) | Value::Number(_)) => return Err(type_error),
        },
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => return Err(type_error),
    };
    let message = match first {
        Value::Object(first) => match first.get_mut("message") {
            None => return Ok(Err("'message'")),
            Some(message) => message,
        },
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => return Err(type_error),
    };
    let Value::Object(message) = message else { return Err(Raised::Python("AttributeError")) };
    Ok(Ok(message.remove("content").filter(value::truthy).unwrap_or_else(|| Value::from(""))))
}

/// A picture as a message carries it.
#[must_use]
pub fn picture(data: &[u8], kind: &str) -> Value {
    json!({"type": "image_url", "image_url": {"url": format!("data:image/{kind};base64,{}", STANDARD.encode(data))}})
}
