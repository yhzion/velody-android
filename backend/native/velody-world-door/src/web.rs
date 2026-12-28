//! O1: `velody_out::web`, asked as `slices/web.py` asks the Python.

use serde::Serialize;
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::OnceLock;
use velody_logic::sys;
use velody_out::net::OutError;
use velody_out::web::{Lookups, ReachError, Web, WebError, fetch};

/// The state of one case: what is remembered of the web, and the web of one job once it has been asked for.
pub(crate) struct State {
    lookups: Lookups,
    web: OnceLock<Web>,
}

impl Default for State {
    fn default() -> Self {
        Self { lookups: Lookups::in_session("0".repeat(32)), web: OnceLock::new() }
    }
}

impl State {
    pub(crate) async fn settle(&self) {
        self.lookups.settle().await;
    }
}

fn status(error: &OutError) -> Value {
    if let OutError::HttpStatus { status, .. } = error {
        json!({"raises": "HTTPError", "status": status})
    } else {
        json!({"raises": "failed"})
    }
}

fn said(error: &WebError) -> Value {
    match error {
        WebError::Net(why) => status(why),
        WebError::Spent => json!({"raises": "Spent"}),
        WebError::Refused => json!({"raises": "SearchRefused"}),
        WebError::Rule(_) | WebError::Unreadable => json!({"raises": "failed"}),
    }
}

fn reached(error: &ReachError) -> Value {
    match error {
        ReachError::Refused(words) => json!({"raises": "Refused", "text": words}),
        ReachError::Net(why) => status(why),
        ReachError::File(_) | ReachError::Raised(_) => json!({"raises": "failed"}),
    }
}

fn got(value: impl Serialize) -> Value {
    serde_json::to_value(value).map_or_else(|why| json!({"not_said": why.to_string()}), |v| json!({"got": v}))
}

fn told<T: Serialize>(result: Result<T, WebError>) -> Value {
    result.map_or_else(|why| said(&why), got)
}

fn worked<T: Serialize>(result: Result<T, ReachError>) -> Value {
    result.map_or_else(|why| reached(&why), got)
}

/// What came of a fetch, in a form that fits a case of many megabytes.
fn shown(raw: &[u8]) -> Value {
    let end = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    json!({"len": raw.len(), "head": end(raw.get(..raw.len().min(200)).unwrap_or(raw)),
        "tail": end(raw.get(raw.len().saturating_sub(100)..).unwrap_or(raw))})
}

fn texts(value: Option<&Value>) -> Option<Vec<String>> {
    value?.as_array()?.iter().map(|one| one.as_str().map(str::to_owned)).collect()
}

fn object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value?.as_object()
}

pub(crate) async fn call(state: &State, name: &str, args: &[Value]) -> Value {
    let text = |at: usize| args.get(at).and_then(Value::as_str);
    let number = |at: usize| args.get(at).and_then(Value::as_i64);
    let web = || state.web.get();
    let answer = async {
        Some(match name {
            "lookup._fetch" => {
                let headers: Vec<(&str, &str)> =
                    object(args.get(1)).into_iter().flatten().filter_map(|(k, v)| Some((k.as_str(), v.as_str()?))).collect();
                let patience = args.get(3).and_then(Value::as_f64)?;
                let stranger = args.get(4).and_then(Value::as_bool)?;
                match fetch(text(0)?.to_owned(), &headers, args.get(2).filter(|body| !body.is_null()), patience, stranger).await {
                    Ok(raw) => got(shown(&raw)),
                    Err(why) => status(&why),
                }
            }
            "lookup.wikipedia" => told(state.lookups.wikipedia(text(0)?, text(1)?, text(2)?).await),
            "lookup._search" => told(state.lookups.search(text(0)?).await),
            "lookup._naver" => told(state.lookups.naver(text(0)?).await.map(|came| (came.0.clone(), came.1.clone()))),
            "lookup._pages" => told(state.lookups.pages(text(0)?).await),
            "lookup.sources" => told(state.lookups.sources(&texts(args.first())?, &texts(args.get(1))?, number(2)?, number(3)?).await),
            "lookup.news" => told(state.lookups.news(text(0)?).await),
            "web.new" => match Web::new(text(0)?) {
                Ok(made) => {
                    drop(state.web.set(made));
                    got(Value::Null)
                }
                Err(why) => reached(&why),
            },
            "web.search" => worked(web()?.search(object(args.first())?).await),
            "web.open" => {
                let home = sys::env_var("HOME").ok()?;
                worked(web()?.open(object(args.first())?, &PathBuf::from(home).join("shared")).await)
            }
            "web.little" => worked(web()?.little().map(|()| Value::Null)),
            "web.check" => worked(web()?.check(text(0)?, object(args.get(1))?).map(|()| Value::Null)),
            _ => return None,
        })
    }
    .await;
    answer.unwrap_or_else(|| json!({"not_asked": name}))
}
