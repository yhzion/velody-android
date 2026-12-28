//! The model of a role, asked from `backend/roles.py`: the one the boss chose first, then the fallbacks of
//! `model_roles.json`; whole answers and answers as they are written. The rules are `velody_logic::roles`.

use crate::model_choice::{ModelError, Models, failure, held, is_away};
use crate::net::{self, OutError, SecretString};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use velody_logic::py;
use velody_logic::roles::{self as rules, Broken, Entry, Line, Reading, RoleError, Then, Written};

const TIMEOUT_S: f64 = 30.0;

/// One whole answer.
#[derive(Debug)]
pub struct RoleResult {
    pub text: String,
    pub model: String,
    pub elapsed_ms: u64,
}

/// What the reader of an answer is told while it is written.
#[derive(Debug, PartialEq, Eq)]
pub enum Said<'a> {
    /// Who writes, and whether it was given time to think; before the first piece of text.
    Served { model: &'a str, thought: bool },
    /// The next piece; "" means that the model is still thinking, so the reader can give up between two pieces.
    Piece(&'a str),
}

/// The pools of the roles and what has been learnt about their models since the start. One for the whole service.
pub struct Roles {
    models: Arc<Models>,
    /// `backend/model_roles.json`, read at every request.
    file: PathBuf,
    start: Instant,
    /// Until when a model that was silent or refused is asked last, in seconds since `start`.
    resting: Mutex<BTreeMap<String, f64>>,
    /// Models whose server does not take the finished thought (any more).
    refused_thoughts: Mutex<BTreeSet<String>>,
}

impl Roles {
    pub fn new(models: Arc<Models>, file: PathBuf) -> Self {
        Self { models, file, start: Instant::now(), resting: Mutex::default(), refused_thoughts: Mutex::default() }
    }

    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    /// The pools, with the entry of a slot standing for the model chosen for it.
    fn load(&self) -> Result<BTreeMap<String, Vec<Entry>>, String> {
        let text = std::fs::read_to_string(&self.file).map_err(|error| format!("the file of the roles: {}", error.kind()))?;
        let data: Value = serde_json::from_str(&text).map_err(|_wrong| "the file of the roles holds no JSON".to_owned())?;
        let Value::Object(pools) = data else {
            return Err("model roles file must contain a JSON object".to_owned());
        };
        let chosen = self.models.current().map_err(|error| error.to_string())?;
        let chosen: BTreeMap<String, String> =
            chosen.into_iter().filter_map(|(slot, model)| Some((slot, model.as_str()?.to_owned()))).collect();
        pools
            .into_iter()
            .map(|(role, entries)| {
                let wrong = || format!("the pool of {role} cannot be read");
                let entries: Vec<Written> = serde_json::from_value(entries).map_err(|_wrong| wrong())?;
                let pool = rules::pool(entries, &chosen).map_err(|_none| wrong())?;
                Ok((role, pool))
            })
            .collect()
    }

    /// The pool of a role as it stands now; empty for a role that has none.
    pub fn entries(&self, role: &str) -> Result<Vec<Entry>, RoleError> {
        let mut pools = self.load().map_err(|message| RoleError { message, attempts: Vec::new() })?;
        Ok(pools.remove(role).unwrap_or_default())
    }

    fn line_up<'a>(&self, entries: &'a [Entry]) -> Vec<&'a Entry> {
        rules::line_up(entries, &held(&self.resting), self.now())
    }

    fn rest(&self, model: &str) {
        held(&self.resting).insert(model.to_owned(), self.now() + rules::REST_S);
    }

    /// Whether a model that turned a request away is asked once more; when it is, the moment before has passed.
    async fn asks_again(&self, error: &OutError, entry: &Entry, behind: &[&Entry], since: f64) -> bool {
        let code = if let OutError::HttpStatus { status, .. } = error { Some(i64::from(*status)) } else { None };
        let again = {
            let resting = held(&self.resting);
            let behind = behind.iter().map(|one| resting.get(&one.model).copied().unwrap_or(0.0));
            rules::asks_again(code, entry.timeout, behind, since, self.now())
        };
        if again {
            tokio::time::sleep(Duration::from_secs_f64(rules::AGAIN_S)).await;
        }
        again
    }

    /// The first whole answer of the role's line.
    pub async fn call(&self, role: &str, messages: &[Value], max_tokens: i64, json_mode: bool) -> Result<RoleResult, RoleError> {
        let started = Instant::now();
        let bare = |message: String| RoleError { message, attempts: Vec::new() };
        let mut pools = self.load().map_err(|why| bare(format!("cannot load model roles: {why}")))?;
        let entries = pools.remove(role).filter(|entries| !entries.is_empty());
        let entries = entries.ok_or_else(|| bare(format!("unknown or empty role: {role}")))?;
        let hinted: Vec<Value>;
        let messages = if json_mode {
            hinted = [json!({"role": "system", "content": rules::JSON_HINT})].into_iter().chain(messages.iter().cloned()).collect();
            &hinted
        } else {
            messages
        };
        let mut attempts = Vec::new();
        let line = self.line_up(&entries);
        for (place, entry) in line.iter().enumerate() {
            let model = &entry.model;
            let behind = line.get(place.saturating_add(1)..).unwrap_or_default();
            let since = self.now();
            let said = loop {
                let timeout = entry.timeout.unwrap_or(TIMEOUT_S);
                match self.models.ask(model, messages, max_tokens, entry.reasoning_effort.as_deref(), timeout).await {
                    Err(ModelError::Call(error)) if self.asks_again(&error, entry, behind, since).await => {}
                    said => break said,
                }
            };
            let why = match said {
                Ok(said) => match rules::answer_of(&said, json_mode) {
                    Ok(text) => {
                        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                        return Ok(RoleResult { text, model: model.clone(), elapsed_ms });
                    }
                    Err(why) => why.to_owned(),
                },
                Err(ModelError::Call(error)) => {
                    // else it is the request that was wrong
                    if is_away(&error) && !failure(&error).wrong_request() {
                        self.rest(model);
                    }
                    failure(&error).reason()
                }
                Err(error) => error.to_string(),
            };
            attempts.push(format!("{model}: {why}"));
        }
        Err(failed(role, attempts))
    }

    /// The answer of `role` while it is being written. The next model is asked only as long as nothing was written: half an
    /// answer may already have been spoken. `thinks`: this one needs thought, also where an entry would skip it. One that
    /// breaks off fails after what there was of it.
    ///
    /// `stop` ends it wherever it stands, the request with it, and `on` may cancel it between two pieces; nothing more is
    /// asked or learnt then, and the call ends well.
    pub async fn stream(
        &self,
        role: &str,
        messages: &[Value],
        max_tokens: i64,
        thinks: bool,
        stop: &CancellationToken,
        mut on: impl FnMut(Said<'_>),
    ) -> Result<(), RoleError> {
        let entries = self.entries(role)?;
        let mut attempts = Vec::new();
        let line = self.line_up(&entries);
        'line: for (place, entry) in line.iter().enumerate() {
            let model = &entry.model;
            let behind = line.get(place.saturating_add(1)..).unwrap_or_default();
            let effort = rules::effort(entry, thinks).filter(|effort| !effort.is_empty());
            let since = self.now();
            let (mut written, mut without, mut dropped) = (false, false, false);
            // a request that is refused is sent again without the finished thought, then without the effort
            loop {
                let thinking = thinks || without;
                let skips = rules::skips_thought(entry, thinking, &held(&self.refused_thoughts));
                let attempt = Attempt {
                    url: self.models.chat_url(),
                    entry,
                    messages,
                    max_tokens,
                    thinks: thinking,
                    refused_efforts: &self.models.refused_efforts,
                    refused_thoughts: &self.refused_thoughts,
                };
                // the exchange is large and would be part of every caller's future
                let reading = Box::pin(pieces(attempt, |text| {
                    if !text.is_empty() && !written {
                        let thought = !skips && !matches!(effort, None | Some("none"));
                        on(Said::Served { model, thought });
                        if without && !dropped {
                            held(&self.refused_thoughts).insert(model.clone());
                            tracing::warn!("{model} refuses the finished thought: it thinks before every answer now");
                        }
                    }
                    written |= !text.is_empty();
                    on(Said::Piece(text));
                    if stop.is_cancelled() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
                }));
                let done = tokio::select! {
                    biased;
                    () = stop.cancelled() => return Ok(()),
                    done = reading => done,
                };
                if stop.is_cancelled() {
                    return Ok(());
                }
                let error = match done {
                    Ok(()) if written => return Ok(()),
                    Ok(()) => {
                        attempts.push(format!("{model}: empty content"));
                        break;
                    }
                    Err(error) => error,
                };
                if !written {
                    let again = tokio::select! {
                        biased;
                        () = stop.cancelled() => return Ok(()),
                        again = self.asks_again(&error, entry, behind, since) => again,
                    };
                    if again {
                        on(Said::Piece("")); // the reader may have given up meanwhile
                        if stop.is_cancelled() {
                            return Ok(());
                        }
                        continue;
                    }
                }
                let why = failure(&error);
                attempts.push(format!("{model}: {}", why.reason()));
                let wrong_request = why.wrong_request();
                if is_away(&error) && !wrong_request {
                    self.rest(model);
                }
                let asked = effort.filter(|effort| !held(&self.models.refused_efforts).contains(&(model.clone(), (*effort).to_owned())));
                let skips_at_all = rules::skips_thought(entry, thinks, &held(&self.refused_thoughts));
                match rules::then(written, wrong_request, without, skips_at_all, asked) {
                    Then::Stop => break 'line,
                    Then::WithoutThought => without = true,
                    Then::WithoutEffort => {
                        if let Some(effort) = asked {
                            held(&self.models.refused_efforts).insert((model.clone(), effort.to_owned()));
                        }
                        dropped = true;
                    }
                    Then::NextModel => break,
                }
            }
        }
        Err(failed(role, attempts))
    }
}

fn failed(role: &str, attempts: Vec<String>) -> RoleError {
    RoleError { message: format!("all attempts failed for role {role}: {}", attempts.join("; ")), attempts }
}

/// One request of one model: what it is sent and what has been learnt about it.
pub struct Attempt<'a> {
    /// The address of the gateway's chat.
    pub url: &'a str,
    pub entry: &'a Entry,
    pub messages: &'a [Value],
    pub max_tokens: i64,
    pub thinks: bool,
    pub refused_efforts: &'a Mutex<HashSet<(String, String)>>,
    pub refused_thoughts: &'a Mutex<BTreeSet<String>>,
}

/// What one model writes, piece by piece; "" whenever it has only been thinking. `on` stops the reading by what it returns.
/// The deadline for the first word is looked at when a line comes; the entry's `timeout` is also how long nothing may come.
pub async fn pieces(attempt: Attempt<'_>, mut on: impl FnMut(&str) -> ControlFlow<()>) -> Result<(), OutError> {
    let Attempt { url, entry, messages, max_tokens, thinks, refused_efforts, refused_thoughts } = attempt;
    let refused =
        rules::effort(entry, thinks).is_some_and(|effort| held(refused_efforts).contains(&(entry.model.clone(), effort.to_owned())));
    let payload = rules::payload(entry, messages.to_vec(), max_tokens, thinks, refused, &held(refused_thoughts))
        .map_err(|_wrong| OutError::Decode("malformed request".into()))?;
    let body = py::num::json_dumps(&Value::Object(payload), false, false, false).into_bytes();
    let timeout = entry.timeout.unwrap_or(TIMEOUT_S);
    let deadline = Duration::try_from_secs_f64(timeout).ok().and_then(|timeout| Instant::now().checked_add(timeout));
    let mut reading = Reading::default();
    let ended = net::model_lines(&SecretString::new(url), body, timeout, |line| {
        let late = deadline.is_some_and(|deadline| Instant::now() > deadline);
        match reading.line(line, late) {
            Ok(Line::Nothing) => ControlFlow::Continue(()),
            Ok(Line::Piece(text)) => match on(&text) {
                ControlFlow::Continue(()) => ControlFlow::Continue(()),
                ControlFlow::Break(()) => ControlFlow::Break(Ok(())),
            },
            Ok(Line::Done) => ControlFlow::Break(Ok(())),
            Err(broken) => ControlFlow::Break(Err(broken)),
        }
    })
    .await?;
    ended.unwrap_or_else(|| reading.end()).map_err(|broken| match broken {
        Broken::StillThinking => OutError::Timeout("still thinking".into()),
        Broken::Malformed => OutError::Decode("malformed response".into()),
        Broken::TooLong => OutError::CutShort("the answer ran into the token limit".into()),
        Broken::Ended => OutError::CutShort("the connection ended before the answer".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::{Models, Roles};
    use std::io;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::{sleep, timeout};
    use tokio_util::sync::CancellationToken;
    use velody_logic::sys;

    // The judge's reader gives up between two pieces; a cancel also comes while nothing arrives.
    #[tokio::test]
    async fn a_cancel_while_the_model_is_silent_closes_the_line_and_asks_nobody_else() -> io::Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}/v1", listener.local_addr()?);
        let folder = std::env::temp_dir().join(format!("velody-roles-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        let pools = folder.join("model_roles.json");
        sys::replace_file(&pools, 0o666, br#"{"quick": [{"model": "a"}, {"model": "b"}]}"#)?;
        let roles = Roles::new(Arc::new(Models::new(&base, folder.join("models.json"))), pools);
        let stop = CancellationToken::new();
        let server = async {
            let (mut line, _) = listener.accept().await?;
            let mut heard = [0; 4096];
            assert!(line.read(&mut heard).await? > 0);
            line.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n").await?;
            sleep(Duration::from_millis(100)).await;
            stop.cancel();
            while line.read(&mut heard).await.is_ok_and(|n| n > 0) {}
            io::Result::Ok(())
        };
        let reader = roles.stream("quick", &[], 5, false, &stop, |_| {});
        let both = timeout(Duration::from_secs(5), async { tokio::join!(server, reader) }).await;
        std::fs::remove_dir_all(&folder)?;
        let (served, read) = both?;
        served?;
        assert!(read.is_ok(), "{read:?}");
        assert!(timeout(Duration::from_millis(100), listener.accept()).await.is_err(), "another model was asked");
        Ok(())
    }
}
