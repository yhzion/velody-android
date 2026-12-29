//! O3: `velody_out::{roles, model_choice}`, asked as `slices/roles.py` asks the Python.

use serde_json::{Value, json};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use velody_logic::roles::RoleError;
use velody_logic::sys;
use velody_out::model_choice::{BASE_URL, ModelError, Models};
use velody_out::net::OutError;
use velody_out::roles::{Roles, Said};

pub(crate) struct State {
    models: Arc<Models>,
    roles: Roles,
}

impl State {
    /// What goes on after an answer is part of what was done.
    pub(crate) async fn settle(&self) {
        self.roles.settle().await;
        self.models.settle().await;
    }

    pub(crate) fn new() -> io::Result<Self> {
        let home = PathBuf::from(sys::env_var("HOME").map_err(io::Error::other)?);
        let models = Arc::new(Models::new(BASE_URL, home.join(".config/velody/models.json")));
        let mut pools = home.join("roles.json");
        if !pools.exists() {
            pools = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../model_roles.json"));
        }
        Ok(Self { roles: Roles::new(Arc::clone(&models), pools), models })
    }
}

/// An attempt as both sides can say it: our words stay, a library's are named by what happened.
fn reason(attempt: &str) -> String {
    let (model, why) = attempt.split_once(": ").unwrap_or((attempt, ""));
    let kind = why.split_once(": ").map_or(why, |(kind, _)| kind);
    let why = if why.starts_with("network error") {
        "network error"
    } else if why == "malformed response" {
        "unreadable"
    } else if kind == "ConnectionResetError" {
        "reset"
    } else if kind == "IncompleteRead" || why == "CutShort: the connection ended before the answer" {
        "cut"
    } else {
        why
    };
    format!("{model}: {why}")
}

fn refused(error: &RoleError) -> Value {
    let message = if error.message.starts_with("cannot load model roles") {
        "cannot load model roles"
    } else if error.message.starts_with("all attempts failed") {
        error.message.split_once(": ").map_or(error.message.as_str(), |(start, _)| start)
    } else {
        &error.message
    };
    json!({"raises": "RoleError", "message": message, "attempts": error.attempts.iter().map(|one| reason(one)).collect::<Vec<_>>()})
}

fn said(error: &ModelError) -> Value {
    let raises = match error {
        ModelError::Call(OutError::HttpStatus { status, .. }) => return json!({"raises": "http", "status": status}),
        ModelError::Empty(model) => return json!({"raises": "empty", "from": model}),
        ModelError::Call(OutError::Timeout(_)) | ModelError::Nobody(_) => "timeout",
        ModelError::Call(OutError::Network(_) | OutError::Tls(_) | OutError::Forbidden(_)) | ModelError::Write(_) => "network",
        ModelError::Call(error @ OutError::Incomplete(_)) if error.body_cut() => "cut",
        ModelError::Call(OutError::Incomplete(_)) => "reset",
        ModelError::Call(_) | ModelError::Malformed | ModelError::UnknownRole(_) | ModelError::Choice(_) | ModelError::Catalog => {
            "unreadable"
        }
    };
    json!({ "raises": raises })
}

fn told<T: serde::Serialize>(result: Result<T, ModelError>) -> Value {
    match result {
        Ok(value) => serde_json::to_value(value).map_or_else(|why| json!({"not_said": why.to_string()}), |v| json!({"got": v})),
        Err(error) => said(&error),
    }
}

/// The reader of an answer: it takes piece by piece and may give up after `stop_after` of them.
async fn stream(state: &State, role: &str, messages: &[Value], max_tokens: i64, thinks: bool, stop_after: Option<u64>) -> Value {
    let stop = CancellationToken::new();
    let (mut pieces, mut served) = (Vec::new(), Vec::new());
    let done = state
        .roles
        .stream(role, messages, max_tokens, thinks, &stop, |one| match one {
            Said::Served { model, thought } => served.push(json!([model, thought])),
            Said::Piece(text) => {
                pieces.push(text.to_owned());
                if stop_after.is_some_and(|n| u64::try_from(pieces.len()).is_ok_and(|len| len >= n)) {
                    stop.cancel();
                }
            }
        })
        .await;
    let raised = done.err().map(|error| refused(&error));
    json!({"got": {"pieces": pieces, "served": served, "raised": raised}})
}

pub(crate) async fn call(state: &State, name: &str, args: &[Value]) -> Value {
    let text = |at: usize| args.get(at).and_then(Value::as_str);
    let whole = |at: usize| args.get(at).and_then(Value::as_i64);
    let seconds = |at: usize| args.get(at).and_then(Value::as_f64);
    let flag = |at: usize| args.get(at).and_then(Value::as_bool);
    let list = |at: usize| args.get(at).and_then(Value::as_array).map(Vec::as_slice);
    let answer = async {
        Some(match name {
            "roles.call_role" => match state.roles.call(text(0)?, list(1)?, whole(2)?, flag(3)?).await {
                Ok(result) => json!({"got": {"text": result.text, "model": result.model}}),
                Err(error) => refused(&error),
            },
            "roles.stream_role" => stream(state, text(0)?, list(1)?, whole(2)?, flag(3)?, args.get(4).and_then(Value::as_u64)).await,
            "model_choice.ask" => told(state.models.ask(text(0)?, list(1)?, whole(2)?, text(3), seconds(4)?).await),
            "model_choice.answer" => told(state.models.answer(text(0)?, list(1)?, whole(2)?, seconds(3)?).await),
            "roles.entries" => match state.roles.entries(text(0)?) {
                Ok(entries) => json!({"got": entries}),
                Err(error) => refused(&error),
            },
            "model_choice.current" => told(state.models.current()),
            "model_choice.pool" => told(state.models.pool(text(0)?)),
            "model_choice.catalog" => told(state.models.catalog().await.map(|list| list.to_vec())),
            "model_choice.choose" => told(state.models.choose(text(0)?, text(1)?).await),
            _ => return None,
        })
    }
    .await;
    answer.unwrap_or_else(|| json!({"not_asked": name}))
}
