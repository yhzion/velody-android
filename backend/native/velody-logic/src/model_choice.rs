//! How a model is asked and answers, from `backend/model_choice.py`.

use crate::py::text::strip;
use serde_json::{Map, Value, json};

/// Muse Glimmer on this workstation.
const GLIMMER: &str = "local/dmvm-flash";
/// A turn without a thought still begins with its own header, paid from the same budget as the answer.
const HEADER_TOKENS: i64 = 8;
/// What a low effort may think, beside its answer.
const LOW_HEADROOM: i64 = 1024;

/// The room a thought of that effort gets beside the answer.
pub fn headroom(effort: &str) -> i64 {
    match effort {
        "low" => LOW_HEADROOM,
        "medium" => 2048,
        "high" => 4096,
        "xhigh" | "max" => 8192,
        _ => 0,
    }
}

/// The chat template of Muse Glimmer 1.5 draws this as a thought that is finished, so the model writes its answer at once (#94).
pub fn finished_thought() -> Value {
    json!({"role": "assistant", "content": "", "reasoning_content": "Answer now.", "reasoning": "Answer now."})
}
/// At its own 1.0 it misreads dates and makes things up while it talks.
const GLIMMER_TEMPERATURE: f64 = 0.3;

/// A request or an answer that lacks what every one has.
#[derive(Debug)]
pub struct Malformed;

fn more_tokens(payload: &mut Map<String, Value>, more: i64) -> Result<(), Malformed> {
    let tokens = payload.get("max_tokens").and_then(Value::as_i64).and_then(|n| n.checked_add(more)).ok_or(Malformed)?;
    payload.insert("max_tokens".to_owned(), json!(tokens));
    Ok(())
}

/// The request as its model takes it. Glimmer cannot be told not to think (`none` is a 400), and left without an effort it thinks at
/// length: it is shown a finished thought instead.
pub fn shaped(mut payload: Map<String, Value>) -> Result<Map<String, Value>, Malformed> {
    let effort = payload.get("reasoning_effort").and_then(Value::as_str);
    let model = payload.get("model").and_then(Value::as_str).ok_or(Malformed)?;
    if effort == Some("none") && model.starts_with("anthropic/") {
        payload.insert("reasoning_effort".to_owned(), json!("minimal"));
        more_tokens(&mut payload, LOW_HEADROOM)?;
        return Ok(payload);
    }
    if model != GLIMMER {
        return Ok(payload);
    }
    let skips = matches!(effort, None | Some("none" | "minimal"));
    if !payload.contains_key("temperature") {
        // one answer taken whole without a thought is a verdict or a pick: sampled, the ear took others' words for his
        let whole = payload.get("stream").and_then(Value::as_bool) != Some(true);
        payload.insert("temperature".to_owned(), if skips && whole { json!(0) } else { json!(GLIMMER_TEMPERATURE) });
    }
    if skips {
        payload.remove("reasoning_effort");
        more_tokens(&mut payload, HEADER_TOKENS)?;
        let messages = payload.get_mut("messages").and_then(Value::as_array_mut).ok_or(Malformed)?;
        let thought = json!({"role": "assistant", "content": "", "reasoning_content": "Answer now.", "reasoning": "Answer now."});
        if messages.last().ok_or(Malformed)? != &thought {
            messages.push(thought);
        }
    }
    Ok(payload)
}

/// What a model has answered.
pub fn answer_in(response: &Value) -> Result<&str, Malformed> {
    match response.pointer("/choices/0/message/content") {
        Some(Value::String(said)) => Ok(strip(said)),
        Some(Value::Null) => Ok(""),
        _ => Err(Malformed),
    }
}
