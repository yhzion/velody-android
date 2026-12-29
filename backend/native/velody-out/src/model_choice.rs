//! Asking the models of the gateway, from `backend/model_choice.py`: one answer of one model, the first answer of a role's
//! line, the list of models and the boss's choice among them. The rules are `velody_logic::model_choice`; here is what is
//! asked, read and written, and what is remembered between two calls.
//!
//! Python asks in a thread (`asyncio.to_thread`), which goes on when the one who asked has given up: what the thread learns
//! about a model is kept, and the next question is asked accordingly. So here what is asked runs beside its caller; a caller
//! that drops its future takes nothing back. What is under way when [`Models`] is dropped ends with it.

use crate::behind::Behind;
use crate::net::{self, Decode, HttpReq, HttpValue, Method, OutError, SecretString};
use futures_util::future::join_all;
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::time::Instant;
use velody_logic::model_choice::{self as rules, Failed, Listed, Role};
use velody_logic::roles::{Failure, REST_S};
use velody_logic::{py, sys};

/// The gateway on this workstation.
pub const BASE_URL: &str = "http://127.0.0.1:10100/v1";
const KEY: &str = "Bearer opencodex-loopback";
const LIST_S: f64 = 10.0;
const PROBE_S: f64 = 2.5;
const CATALOG: Duration = Duration::from_secs(600);

/// Why a model gave no answer, or why there is no list and no choice.
#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("{0}")]
    Call(#[from] OutError),
    #[error("malformed response")]
    Malformed,
    #[error("an empty answer from {0}")]
    Empty(String),
    #[error("nobody has answered for {0}")]
    Nobody(&'static str),
    #[error("unknown role: {0}")]
    UnknownRole(String),
    /// The file of the boss's choice cannot be read.
    #[error("the models file {0}")]
    Choice(&'static str),
    #[error("the models file cannot be written: {0}")]
    Write(io::ErrorKind),
    /// The gateway's list is not shaped as one.
    #[error("the model list cannot be read")]
    Catalog,
}

impl ModelError {
    /// Whether this is what Python's `except (OSError, ValueError)` takes: an answer that stopped short is neither.
    pub(crate) fn is_caught(&self) -> bool {
        !matches!(self, ModelError::Call(error) if error.body_cut())
    }
}

/// How a call failed, in the words the line-up of a role keeps.
pub(crate) fn failure(error: &OutError) -> Failure {
    let other = |kind: &str| Failure::Other(kind.to_owned(), error.to_string());
    match error {
        OutError::HttpStatus { status, .. } => Failure::Http(i64::from(*status)),
        OutError::Timeout(_) => Failure::Timeout,
        OutError::Network(why) | OutError::Tls(why) | OutError::Forbidden(why) => Failure::Network(why.clone()),
        OutError::Decode(_) => Failure::Malformed,
        OutError::Incomplete(_) if error.body_cut() => other("IncompleteRead"),
        OutError::Incomplete(_) => other("ConnectionResetError"),
        OutError::CutShort(_) => other("CutShort"),
        OutError::Refused(_)
        | OutError::ModelRefused { .. }
        | OutError::Declined(_)
        | OutError::HaruError { .. }
        | OutError::TooLarge(_) => other(error.kind()),
    }
}

/// Whether Python raises an `OSError` here: the model is at fault or away, not what it wrote.
pub(crate) fn is_away(error: &OutError) -> bool {
    matches!(
        error,
        OutError::HttpStatus { .. }
            | OutError::Timeout(_)
            | OutError::Network(_)
            | OutError::Tls(_)
            | OutError::Forbidden(_)
            | OutError::Incomplete(_)
    ) && !error.body_cut()
}

/// A call that went away without an answer: only the end of the program does that.
pub(crate) fn given_up() -> OutError {
    OutError::Network("the call was given up".into())
}

/// A lock held for a look or a change, never across an await: a panic elsewhere leaves the value whole.
pub(crate) fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Kept {
    list: Arc<[Listed]>,
    at: Instant,
}

/// The gateway, the boss's choice and what has been learnt about the models since the start. One for the whole service.
pub struct Models {
    pub(crate) learnt: Arc<Learnt>,
    behind: Behind,
}

/// What the askings share with the one who started them; they may outlast their caller.
pub(crate) struct Learnt {
    chat_url: String,
    list_url: String,
    /// `~/.config/velody/models.json`, read each time it is needed: the other service writes it too.
    choice: PathBuf,
    /// The efforts a model has turned away.
    pub(crate) refused_efforts: Mutex<HashSet<(String, String)>>,
    /// Until when a model that has turned a request away is asked last.
    rests: Mutex<HashMap<String, Instant>>,
    catalog: tokio::sync::Mutex<Kept>,
    choosing: Mutex<()>,
}

impl Models {
    /// `base`: the gateway's address, `BASE_URL` outside a test.
    pub fn new(base: &str, choice: PathBuf) -> Self {
        let learnt = Learnt {
            chat_url: format!("{base}/chat/completions"),
            list_url: format!("{base}/models"),
            choice,
            refused_efforts: Mutex::default(),
            rests: Mutex::default(),
            catalog: tokio::sync::Mutex::new(Kept { list: Arc::default(), at: Instant::now() }),
            choosing: Mutex::default(),
        };
        Self { learnt: Arc::new(learnt), behind: Behind::default() }
    }

    /// Runs `work` to its end, whether or not the caller waits for it.
    async fn beside<T: Send + 'static, F>(&self, work: impl FnOnce(Arc<Learnt>) -> F) -> Result<T, ModelError>
    where
        F: Future<Output = Result<T, ModelError>> + Send + 'static,
    {
        self.behind.start(work(Arc::clone(&self.learnt))).await.unwrap_or_else(|_gone| Err(given_up().into()))
    }

    /// Waits for what is still being asked.
    pub async fn settle(&self) {
        self.behind.settle().await;
    }

    pub fn current(&self) -> Result<Map<String, Value>, ModelError> {
        self.learnt.current()
    }

    pub fn chosen(&self, role: &str) -> Result<String, ModelError> {
        self.learnt.chosen(role)
    }

    /// The chosen model, then those that stand in for it.
    pub fn pool(&self, role: &str) -> Result<Vec<String>, ModelError> {
        let spec = rules::named(role).ok_or_else(|| ModelError::UnknownRole(role.to_owned()))?;
        let chosen = self.chosen(role)?;
        Ok(rules::pool(spec, Some(&chosen)).into_iter().map(str::to_owned).collect())
    }

    /// The model's answer. A model that does not know this effort value answers with its own.
    pub async fn ask(
        &self,
        model: &str,
        messages: &[Value],
        max_tokens: i64,
        effort: Option<&str>,
        timeout_s: f64,
    ) -> Result<String, ModelError> {
        let (model, messages, effort) = (model.to_owned(), messages.to_vec(), effort.map(str::to_owned));
        self.beside(|learnt| async move { learnt.ask(&model, &messages, max_tokens, effort.as_deref(), timeout_s, false).await }).await
    }

    /// The first answer for `role` in `within_s` seconds, of the chosen model or of the next one that stands in for it. A
    /// model that has just failed is asked last; one that is only slow has had its time, and nobody else is asked.
    pub async fn answer(&self, role: &str, messages: &[Value], max_tokens: i64, within_s: f64) -> Result<String, ModelError> {
        let (role, messages) = (role.to_owned(), messages.to_vec());
        self.beside(|learnt| async move { learnt.answer(&role, &messages, max_tokens, within_s).await }).await
    }

    /// Models that can talk, provider by provider, the best that answers now first. Empty only when the gateway has never
    /// been reachable.
    pub async fn catalog(&self) -> Result<Arc<[Listed]>, ModelError> {
        self.beside(|learnt| async move { learnt.catalog().await }).await
    }

    /// Uses this model for a role from now on. `Some`: why not, in words for him; the choice stays as it was.
    pub async fn choose(&self, slot: &str, id: &str) -> Result<Option<String>, ModelError> {
        let (slot, id) = (slot.to_owned(), id.to_owned());
        self.beside(|learnt| async move { learnt.choose(&slot, &id).await }).await
    }
}

impl Learnt {
    pub(crate) fn chat_url(&self) -> &str {
        &self.chat_url
    }

    /// The model id in use for every role. The file is small and read where it is asked for, as in Python.
    pub(crate) fn current(&self) -> Result<Map<String, Value>, ModelError> {
        let stored = match std::fs::read_to_string(&self.choice) {
            Ok(text) => serde_json::from_str(&text).map_err(|_wrong| ModelError::Choice("holds no JSON object"))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Map::new(),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => return Err(ModelError::Choice("is no text")),
            Err(_) => return Err(ModelError::Choice("cannot be opened")),
        };
        Ok(rules::current(stored))
    }

    pub(crate) fn chosen(&self, role: &str) -> Result<String, ModelError> {
        match self.current()?.remove(role) {
            Some(Value::String(model)) => Ok(model),
            Some(_) => Err(ModelError::Choice("names no model for a role")),
            None => Err(ModelError::UnknownRole(role.to_owned())),
        }
    }

    /// `told`: the words of a refusal are read, to be told to him; else the line is closed at the status, as `urllib` does.
    async fn post(&self, payload: Map<String, Value>, timeout_s: f64, told: bool) -> Result<Value, OutError> {
        let body = py::num::json_dumps(&Value::Object(payload), false, false, false).into_bytes();
        let mut request = HttpReq {
            url: SecretString::new(self.chat_url.as_str()),
            method: Method::Post,
            body: Some(body),
            timeout_s,
            decode: Decode::Json,
            error_body: told,
            ..HttpReq::default()
        };
        request.headers.set("Content-Type", "application/json");
        request.headers.set("Authorization", KEY);
        json_of(request).await
    }

    async fn taken(
        &self,
        model: &str,
        messages: &[Value],
        max_tokens: i64,
        effort: Option<&str>,
        timeout_s: f64,
        told: bool,
    ) -> Result<String, ModelError> {
        let mut payload = Map::new();
        payload.insert("model".to_owned(), json!(model));
        payload.insert("messages".to_owned(), Value::Array(messages.to_vec()));
        payload.insert("max_tokens".to_owned(), json!(max_tokens));
        if let Some(effort) = effort {
            payload.insert("reasoning_effort".to_owned(), json!(effort));
        }
        let payload = rules::shaped(payload).map_err(|_wrong| ModelError::Malformed)?;
        let response = self.post(payload, timeout_s, told).await?;
        rules::answer_in(&response).map(str::to_owned).map_err(|_wrong| ModelError::Malformed)
    }

    pub(crate) async fn ask(
        &self,
        model: &str,
        messages: &[Value],
        max_tokens: i64,
        effort: Option<&str>,
        timeout_s: f64,
        told: bool,
    ) -> Result<String, ModelError> {
        let effort = effort.filter(|effort| !effort.is_empty());
        let asked = effort.filter(|effort| !held(&self.refused_efforts).contains(&(model.to_owned(), (*effort).to_owned())));
        if let Some(effort) = asked {
            let room = max_tokens.saturating_add(rules::headroom(effort));
            match self.taken(model, messages, room, Some(effort), timeout_s, told).await {
                Err(ModelError::Call(OutError::HttpStatus { status: 400 | 422, .. })) => {}
                said => return said,
            }
        }
        // Left to itself a model may think at length.
        let room = max_tokens.saturating_add(if effort.is_some() { rules::headroom("high") } else { 0 });
        let said = self.taken(model, messages, room, None, timeout_s, told).await?;
        if let Some(effort) = effort {
            held(&self.refused_efforts).insert((model.to_owned(), effort.to_owned()));
        }
        Ok(said)
    }

    async fn answer(&self, role: &str, messages: &[Value], max_tokens: i64, within_s: f64) -> Result<String, ModelError> {
        let spec = rules::named(role).ok_or_else(|| ModelError::UnknownRole(role.to_owned()))?;
        let now = Instant::now();
        let until = Duration::try_from_secs_f64(within_s).ok().and_then(|within| now.checked_add(within)).unwrap_or(now);
        let chosen = self.chosen(role)?;
        let mut line = rules::pool(spec, Some(&chosen));
        {
            let rests = held(&self.rests);
            line.sort_by_key(|model| rests.get(*model).is_some_and(|end| *end > now));
        }
        let mut failed = None;
        for model in line {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match self.ask(model, messages, max_tokens, Some(spec.effort), left.as_secs_f64(), false).await {
                Ok(said) if !said.is_empty() => {
                    held(&self.rests).remove(model);
                    return Ok(said);
                }
                Ok(_) => failed = Some(ModelError::Empty(model.to_owned())),
                Err(error) if error.is_caught() => failed = Some(error),
                Err(error) => return Err(error),
            }
            if let Some(end) = Instant::now().checked_add(Duration::from_secs_f64(REST_S)) {
                held(&self.rests).insert(model.to_owned(), end);
            }
        }
        Err(failed.unwrap_or(ModelError::Nobody(spec.id)))
    }

    /// The gateway's models. `Ok(None)`: it cannot be reached or says nothing that can be read.
    async fn listed(&self) -> Result<Option<Value>, ModelError> {
        let mut request =
            HttpReq { url: SecretString::new(self.list_url.as_str()), timeout_s: LIST_S, error_body: false, ..HttpReq::default() };
        request.headers.set("Content-Type", "application/json");
        request.headers.set("Authorization", KEY);
        match json_of(request).await {
            Ok(Value::Object(mut list)) => list.remove("data").map(Some).ok_or(ModelError::Catalog),
            Ok(_) => Err(ModelError::Catalog),
            Err(error) if error.body_cut() => Err(error.into()),
            Err(_) => Ok(None),
        }
    }

    /// Whether a provider turns every request away now: out of credit, over its limit or unreachable. Slow is not absent.
    async fn turns_away(&self, model: &str) -> Result<bool, ModelError> {
        let mut payload = Map::new();
        payload.insert("model".to_owned(), json!(model));
        payload.insert("messages".to_owned(), json!([{"role": "user", "content": "안녕"}]));
        payload.insert("max_tokens".to_owned(), json!(16));
        match self.post(payload, PROBE_S, false).await {
            Err(OutError::HttpStatus { status, .. }) => Ok(rules::turns_away(status)),
            Err(error) if error.body_cut() => Err(error.into()),
            Ok(_) | Err(_) => Ok(false),
        }
    }

    async fn catalog(&self) -> Result<Arc<[Listed]>, ModelError> {
        let mut kept = self.catalog.lock().await;
        if !kept.list.is_empty() && kept.at.elapsed() < CATALOG {
            return Ok(Arc::clone(&kept.list));
        }
        let Some(listed) = self.listed().await? else {
            return Ok(Arc::clone(&kept.list));
        };
        let found = rules::by_provider(&listed).map_err(|_odd| ModelError::Catalog)?;
        // each provider is tried with its last, the cheapest
        let away = join_all(found.iter().map(|(name, ids)| async move {
            match ids.last() {
                Some(model) => self.turns_away(model).await.map(|away| away.then(|| name.clone())),
                None => Ok(None),
            }
        }))
        .await;
        let resting = away.into_iter().filter_map(Result::transpose).collect::<Result<BTreeSet<_>, _>>()?;
        kept.list = rules::listing(found, &resting).map_err(|_wrong| ModelError::Catalog)?.into();
        kept.at = Instant::now();
        Ok(Arc::clone(&kept.list))
    }

    async fn choose(&self, slot: &str, id: &str) -> Result<Option<String>, ModelError> {
        let role = rules::named(slot).ok_or_else(|| ModelError::UnknownRole(slot.to_owned()))?;
        if !self.catalog().await?.iter().any(|model| model.id == id) {
            return Ok(Some("This model isn't listed right now.".to_owned()));
        }
        if let Some(why) = self.unfit(id, role).await? {
            let name = rules::readable(id).map_err(|_wrong| ModelError::Catalog)?;
            return Ok(Some(format!("Couldn't switch to {name}. {why}")));
        }
        let _choosing = held(&self.choosing);
        if let Some(folder) = self.choice.parent() {
            std::fs::create_dir_all(folder).map_err(|error| ModelError::Write(error.kind()))?;
        }
        let mut choice = self.current()?;
        choice.insert(slot.to_owned(), json!(id));
        sys::replace_file(&self.choice, 0o666, written(&choice)?.as_bytes()).map_err(|error| ModelError::Write(error.kind()))?;
        Ok(None)
    }

    /// Tries the model the way this role will use it: `Some` says why it will not do.
    async fn unfit(&self, id: &str, role: &Role) -> Result<Option<String>, ModelError> {
        let failed = match self.ask(id, &rules::trial(role), 60, Some(role.effort), role.within, true).await {
            Ok(said) if said.is_empty() => return Ok(Some("The reply was empty.".to_owned())),
            Ok(said) => {
                let blind = role.sees && !rules::saw_red(&said).map_err(|_wrong| ModelError::Malformed)?;
                return Ok(blind.then(|| "The model didn't recognize the image.".to_owned()));
            }
            Err(error) => error,
        };
        let failed = match &failed {
            ModelError::Call(OutError::HttpStatus { status, body, .. }) => Failed::Refused(*status, body),
            ModelError::Call(OutError::Timeout(_)) => Failed::TooSlow,
            ModelError::Call(error) if is_away(error) => Failed::NoConnection,
            ModelError::Call(_)
            | ModelError::Malformed
            | ModelError::Empty(_)
            | ModelError::Nobody(_)
            | ModelError::UnknownRole(_)
            | ModelError::Choice(_)
            | ModelError::Write(_)
            | ModelError::Catalog => Failed::Unreadable,
        };
        rules::why(&failed, role).map(Some).map_err(|_wrong| ModelError::Malformed)
    }
}

async fn json_of(request: HttpReq) -> Result<Value, OutError> {
    match net::http(request).await?.value {
        HttpValue::Json(value) => Ok(value),
        HttpValue::Raw(_) | HttpValue::Text(_) => Err(OutError::Decode("not JSON".into())),
    }
}

/// `json.dumps(choice, indent=2)` and the end of the line: all but ASCII is escaped.
fn written(choice: &Map<String, Value>) -> Result<String, ModelError> {
    let pretty = serde_json::to_string_pretty(choice).map_err(|_wrong| ModelError::Choice("cannot be written down"))?;
    let mut out = String::with_capacity(pretty.len().saturating_add(1));
    for c in pretty.chars() {
        if c < '\u{7f}' {
            out.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out.push('\n');
    Ok(out)
}
