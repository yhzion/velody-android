//! A model that is not the job, and hears nothing from it, puts code into words (`backend/agent_explain.py`).

use super::Error;
use crate::model_choice::Models;
use serde_json::{Value, json};
use velody_logic::agent_explain::{self as rules, ASKS, NOT_SAID, WITHIN_S};
use velody_logic::py::num::json_dumps;

/// What these (name, text) do, as he is to hear it; `Refused` when it cannot be said.
pub(super) async fn explain(models: &Models, place: &str, code: &[(Value, Value)]) -> Result<String, Error> {
    let texts: Vec<&str> = code.iter().map(|(_, text)| text.as_str()).collect::<Option<_>>().ok_or(Error::Failed("TypeError"))?;
    rules::fits(texts.iter().copied())?;
    let listed: Vec<Value> = code.iter().map(|(name, text)| json!({"name": name, "text": text})).collect();
    let given = json_dumps(&json!({"where": place, "code": listed}), false, false, false);
    let asked = [json!({"role": "system", "content": ASKS}), json!({"role": "user", "content": given})];
    let answer = match models.answer("agent", &asked, 500, WITHIN_S).await {
        Ok(answer) => answer,
        Err(why) if why.is_caught() => return Err(Error::Refused(NOT_SAID.to_owned())),
        Err(_) => return Err(Error::Failed("IncompleteRead")),
    };
    Ok(rules::told(&answer, texts.iter().copied())?)
}
