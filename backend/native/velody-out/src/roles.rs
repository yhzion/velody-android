//! The model of a role, asked from `backend/roles.py`: the one the boss chose first, then the fallbacks of
//! `model_roles.json`; whole answers and answers as they are written. The rules are `velody_logic::roles`.
//!
//! Python calls in a thread that goes on when its asker has given up, and reads an answer as it is written in a thread that
//! looks between two pieces whether anyone still wants them. So here both run beside their caller: a whole answer is asked
//! for to its end, and an answer being written is read up to its next piece; what is learnt about a model is kept. What is
//! under way when [`Roles`] is dropped ends with it.

use crate::behind::Behind;
use crate::model_choice::{Learnt, ModelError, Models, failure, given_up, held, is_away};
use crate::net::{self, OutError, SecretString};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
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

/// What the reading hands to whoever still wants it.
enum Told {
    Served { model: String, thought: bool },
    Piece(String),
}

/// Whoever reads an answer, seen from the reading of it.
struct Reader(mpsc::Sender<(Told, oneshot::Sender<bool>)>);

impl Reader {
    /// Hands one over and waits until it has been taken, as a generator waits at its `yield`. False: nobody wants more.
    async fn takes(&self, told: Told) -> bool {
        let (go_on, taken) = oneshot::channel();
        self.0.send((told, go_on)).await.is_ok() && taken.await.unwrap_or(false)
    }
}

/// The pools of the roles and what has been learnt about their models since the start. One for the whole service.
pub struct Roles {
    learnt: Arc<Pools>,
    behind: Behind,
}

/// What the calls share with the one who started them; they may outlast their caller.
struct Pools {
    models: Arc<Learnt>,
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
        let pools = Pools {
            models: Arc::clone(&models.learnt),
            file,
            start: Instant::now(),
            resting: Mutex::default(),
            refused_thoughts: Mutex::default(),
        };
        Self { learnt: Arc::new(pools), behind: Behind::default() }
    }

    /// Waits for what is still being asked.
    pub async fn settle(&self) {
        self.behind.settle().await;
    }

    /// The pool of a role as it stands now; empty for a role that has none.
    pub fn entries(&self, role: &str) -> Result<Vec<Entry>, RoleError> {
        self.learnt.entries(role)
    }

    /// The first whole answer of the role's line.
    pub async fn call(&self, role: &str, messages: &[Value], max_tokens: i64, json_mode: bool) -> Result<RoleResult, RoleError> {
        let pools = Arc::clone(&self.learnt);
        let (role, messages) = (role.to_owned(), messages.to_vec());
        let done = self.behind.start(async move { pools.call(&role, &messages, max_tokens, json_mode).await });
        done.await.unwrap_or_else(|_gone| Err(gone()))
    }

    /// The answer of `role` while it is being written. The next model is asked only as long as nothing was written: half an
    /// answer may already have been spoken. `thinks`: this one needs thought, also where an entry would skip it. One that
    /// breaks off fails after what there was of it.
    ///
    /// The caller gives up by dropping the future or by cancelling `stop`, also from within `on`: the call ends well at
    /// once and `on` hears no more. The reading itself goes on up to the next piece, as the thread of the Python does.
    pub async fn stream(
        &self,
        role: &str,
        messages: &[Value],
        max_tokens: i64,
        thinks: bool,
        stop: &CancellationToken,
        mut on: impl FnMut(Said<'_>),
    ) -> Result<(), RoleError> {
        if stop.is_cancelled() {
            return Ok(());
        }
        let pools = Arc::clone(&self.learnt);
        let (role, messages) = (role.to_owned(), messages.to_vec());
        let (tell, mut hear) = mpsc::channel(1);
        let done = self.behind.start(async move { pools.stream(&role, &messages, max_tokens, thinks, &Reader(tell)).await });
        loop {
            let next = tokio::select! {
                biased;
                () = stop.cancelled() => return Ok(()),
                next = hear.recv() => next,
            };
            let Some((told, go_on)) = next else { break };
            match &told {
                Told::Served { model, thought } => on(Said::Served { model, thought: *thought }),
                Told::Piece(text) => on(Said::Piece(text)),
            }
            // the reading may have gone away with the program
            go_on.send(!stop.is_cancelled()).unwrap_or_default();
        }
        done.await.unwrap_or_else(|_gone| Err(gone()))
    }
}

fn gone() -> RoleError {
    RoleError { message: given_up().to_string(), attempts: Vec::new() }
}

impl Pools {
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

    fn entries(&self, role: &str) -> Result<Vec<Entry>, RoleError> {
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

    async fn call(&self, role: &str, messages: &[Value], max_tokens: i64, json_mode: bool) -> Result<RoleResult, RoleError> {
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
                match self.models.ask(model, messages, max_tokens, entry.reasoning_effort.as_deref(), timeout, false).await {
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

    async fn stream(&self, role: &str, messages: &[Value], max_tokens: i64, thinks: bool, reader: &Reader) -> Result<(), RoleError> {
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
                let done = match Box::pin(Pieces::open(attempt)).await {
                    Err(error) => Err(error),
                    Ok(mut pieces) => loop {
                        let text = match pieces.next().await {
                            Ok(Some(text)) => text,
                            Ok(None) => break Ok(()),
                            Err(error) => break Err(error),
                        };
                        if !text.is_empty() && !written {
                            if without && !dropped {
                                held(&self.refused_thoughts).insert(model.clone());
                                tracing::warn!("{model} refuses the finished thought: it thinks before every answer now");
                            }
                            let thought = !skips && !matches!(effort, None | Some("none"));
                            reader.takes(Told::Served { model: model.clone(), thought }).await;
                        }
                        written |= !text.is_empty();
                        if !reader.takes(Told::Piece(text)).await {
                            return Ok(());
                        }
                    },
                };
                let error = match done {
                    Ok(()) if written => return Ok(()),
                    Ok(()) => {
                        attempts.push(format!("{model}: empty content"));
                        break;
                    }
                    Err(error) => error,
                };
                if !written && self.asks_again(&error, entry, behind, since).await {
                    if !reader.takes(Told::Piece(String::new())).await {
                        return Ok(()); // the reader has given up meanwhile
                    }
                    continue;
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

/// What one model writes, piece by piece, as a generator: nothing is read before the next piece is asked for.
pub struct Pieces {
    lines: net::ModelLines,
    reading: Reading,
    /// For the first word; it is looked at when a line comes. The entry's `timeout` is also how long nothing may come.
    deadline: Option<Instant>,
}

impl Pieces {
    pub async fn open(attempt: Attempt<'_>) -> Result<Self, OutError> {
        let Attempt { url, entry, messages, max_tokens, thinks, refused_efforts, refused_thoughts } = attempt;
        let refused =
            rules::effort(entry, thinks).is_some_and(|effort| held(refused_efforts).contains(&(entry.model.clone(), effort.to_owned())));
        let payload = rules::payload(entry, messages.to_vec(), max_tokens, thinks, refused, &held(refused_thoughts))
            .map_err(|_wrong| OutError::Decode("malformed request".into()))?;
        let body = py::num::json_dumps(&Value::Object(payload), false, false, false).into_bytes();
        let timeout = entry.timeout.unwrap_or(TIMEOUT_S);
        let deadline = Duration::try_from_secs_f64(timeout).ok().and_then(|timeout| Instant::now().checked_add(timeout));
        let lines = net::ModelLines::open(&SecretString::new(url), body, timeout).await?;
        Ok(Self { lines, reading: Reading::default(), deadline })
    }

    /// The next piece; "" whenever the model has only been thinking. `None`: the answer is complete.
    pub async fn next(&mut self) -> Result<Option<String>, OutError> {
        loop {
            let Some(line) = self.lines.next().await? else {
                return self.reading.end().map(|()| None).map_err(broken);
            };
            let late = self.deadline.is_some_and(|deadline| Instant::now() > deadline);
            match self.reading.line(line, late).map_err(broken)? {
                Line::Nothing => {}
                Line::Piece(text) => return Ok(Some(text)),
                Line::Done => return Ok(None),
            }
        }
    }
}

fn broken(why: Broken) -> OutError {
    match why {
        Broken::StillThinking => OutError::Timeout("still thinking".into()),
        Broken::Malformed => OutError::Decode("malformed response".into()),
        Broken::TooLong => OutError::CutShort("the answer ran into the token limit".into()),
        Broken::Ended => OutError::CutShort("the connection ended before the answer".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Models, Roles, Said, held};
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::time::timeout;
    use tokio_util::sync::CancellationToken;
    use velody_logic::sys;

    const PATIENCE: Duration = Duration::from_secs(5);
    /// Long before the silent model's time is up.
    const AT_ONCE: Duration = Duration::from_millis(100);

    /// A folder of one test, with the pool "quick" of the models `a` and `b`, and `a` chosen for "fast".
    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> io::Result<Self> {
            let folder = std::env::temp_dir().join(format!("velody-roles-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder)?;
            let pools = br#"{"quick": [{"model": "a", "timeout": 0.5}, {"model": "b", "timeout": 2}]}"#;
            sys::replace_file(&folder.join("model_roles.json"), 0o666, pools)?;
            sys::replace_file(&folder.join("models.json"), 0o666, br#"{"fast": "a"}"#)?;
            Ok(Self(folder))
        }

        fn clients(&self, base: &str) -> (Arc<Models>, Roles) {
            let models = Arc::new(Models::new(base, self.0.join("models.json")));
            (Arc::clone(&models), Roles::new(models, self.0.join("model_roles.json")))
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            drop(std::fs::remove_dir_all(Path::new(&self.0)));
        }
    }

    async fn request(line: &mut TcpStream) -> io::Result<String> {
        let mut heard = Vec::new();
        while !heard.ends_with(b"}") {
            if line.read_buf(&mut heard).await? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        Ok(String::from_utf8_lossy(&heard).into_owned())
    }

    /// A gateway whose model `a` takes a request and never answers; the others answer at once. `asked`: the models, in order.
    async fn gateway(listener: TcpListener, asked: &Mutex<Vec<String>>) -> io::Result<()> {
        let mut silent = Vec::new();
        loop {
            let (mut line, _) = listener.accept().await?;
            let heard = request(&mut line).await?;
            let model = heard.split(r#""model": ""#).nth(1).and_then(|rest| rest.split('"').next()).unwrap_or_default();
            held(asked).push(model.to_owned());
            if model == "a" {
                silent.push(line);
                continue;
            }
            let body = if heard.contains(r#""stream": true"#) {
                "data: {\"choices\": [{\"delta\": {\"content\": \"yes\"}, \"finish_reason\": \"stop\"}]}\n\ndata: [DONE]\n\n"
            } else {
                r#"{"choices": [{"message": {"content": "yes"}}]}"#
            };
            line.write_all(format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes())
                .await?;
        }
    }

    /// Runs `asker` against a played gateway; returns which models were asked.
    async fn asked_by<F: Future<Output = io::Result<()>>>(asker: impl FnOnce(String) -> F) -> io::Result<Vec<String>> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}/v1", listener.local_addr()?);
        let asked = Mutex::default();
        tokio::select! {
            served = gateway(listener, &asked) => served?,
            done = timeout(PATIENCE, asker(base)) => done??,
        }
        Ok(std::mem::take(&mut *held(&asked)))
    }

    #[tokio::test]
    async fn a_silent_model_is_set_back_although_its_asker_has_left() -> io::Result<()> {
        let home = Home::new("left")?;
        let asked = asked_by(async |base| {
            let (models, roles) = home.clients(&base);
            assert!(timeout(AT_ONCE, roles.call("quick", &[], 5, false)).await.is_err());
            assert!(timeout(AT_ONCE, models.answer("fast", &[], 2, 0.5)).await.is_err());
            roles.settle().await;
            models.settle().await;
            let whole = roles.call("quick", &[], 5, false).await.map_err(|why| io::Error::other(why.message))?;
            assert_eq!(whole.model, "b");
            assert_eq!(models.answer("fast", &[], 2, 0.5).await.map_err(io::Error::other)?, "yes");
            Ok(())
        })
        .await?;
        // the first two find `a` silent; its own stand-in is asked for the call that nobody waits for any more
        let count = |name: &str| asked.iter().filter(|one| *one == name).count();
        assert_eq!((count("a"), count("b"), count("anthropic/claude-sonnet-5-6")), (2, 2, 1), "{asked:?}");
        Ok(())
    }

    #[tokio::test]
    async fn a_reader_that_stops_is_free_at_once_and_the_silent_model_is_still_set_back() -> io::Result<()> {
        let home = Home::new("stops")?;
        let asked = asked_by(async |base| {
            let (_, roles) = home.clients(&base);
            let stop = CancellationToken::new();
            let mut heard = 0;
            let (read, ()) = tokio::join!(timeout(AT_ONCE * 2, roles.stream("quick", &[], 5, false, &stop, |_| heard += 1)), async {
                tokio::time::sleep(AT_ONCE).await;
                stop.cancel();
            });
            assert!(read.is_ok_and(|read| read.is_ok()) && heard == 0);
            roles.settle().await;
            let mut said = String::new();
            let never = CancellationToken::new();
            let again = roles.stream("quick", &[], 5, false, &never, |one| {
                if let Said::Piece(text) = one {
                    said.push_str(text);
                }
            });
            again.await.map_err(|why| io::Error::other(why.message))?;
            assert_eq!(said, "yes");
            Ok(())
        })
        .await?;
        assert_eq!(asked, ["a", "b", "b"]);
        Ok(())
    }

    #[tokio::test]
    async fn what_is_under_way_ends_with_the_clients() -> io::Result<()> {
        let home = Home::new("ends")?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let (models, roles) = home.clients(&format!("http://{}/v1", listener.local_addr()?));
        let asker = async {
            assert!(timeout(AT_ONCE, roles.call("quick", &[], 5, false)).await.is_err());
            drop((models, roles));
        };
        let server = async {
            let (mut line, _) = listener.accept().await?;
            request(&mut line).await?;
            // the end of the line, long before the model's time is up
            timeout(AT_ONCE * 3, line.read(&mut [0; 1])).await?
        };
        let (read, ()) = tokio::join!(server, asker);
        assert_eq!(read?, 0);
        Ok(())
    }
}
