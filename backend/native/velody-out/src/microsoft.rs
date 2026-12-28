//! His company account at Microsoft 365, to be read and nothing else, with a sign-in of Velody's own, from `backend/microsoft.py`:
//! how he signs in, his calendar and his mail.
//!
//! He signs in on Microsoft's page, in the browser of his phone. The gateway keeps what proves that it began this (`begin`) and
//! exchanges the code that comes back for tokens (`finish`). They lie in one file of this machine that nobody else may read, and are
//! in no log, no error, no answer and no prompt: what Microsoft says is never passed on, only what is made of it here. A refresh
//! token is spent by its use, so there is one lock for every process that may want a new one, the gateway and the brokers of the
//! agent, old and new, and the new one is on the disk before it is used.
//!
//! His mail and his calendar are approved by an administrator of the company, perhaps not on the same day. Asked for one that is
//! not approved, Microsoft lets nobody in. So the sign-in itself asks for neither; which of them may be read shows when a token for
//! it is asked for, and one goes without the other.
//!
//! Graph is asked with GET and nowhere else than at its own address. What is read is not written down here.

mod graph;
mod sign_in;

pub use graph::{Letter, Mail, Mails};

use crate::owned::Owned;
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    fmt,
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};
use velody_logic::py::{re::Re, text, value};
use velody_logic::sys;

pub use velody_logic::microsoft::ID;

/// Which app of the company it is; what he has signed in with; who may write the latter now.
const APP: &str = "microsoft.json";
const KEPT: &str = "microsoft-token.json";
const LOCK: &str = "microsoft.lock";

const AWAY: &str = "회사 마이크로소프트 계정에 지금은 닿지 못했다";
pub const NO_APP: &str = "Your organization has not registered this app yet. Connect here after registration.";
const SIGNED_OUT: &str = "회사 마이크로소프트 계정의 로그인이 풀려 있다. 앱 설정의 연결에서 다시 로그인해야 읽을 수 있다";

/// All that is ever asked for, by the means it serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Mail,
    Calendar,
}

impl Scope {
    pub const ALL: [Self; 2] = [Self::Mail, Self::Calendar];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Mail => "mail",
            Self::Calendar => "calendar",
        }
    }

    const fn right(self) -> &'static str {
        match self {
            Self::Mail => "Mail.Read",
            Self::Calendar => "Calendars.Read",
        }
    }

    const fn unapproved(self) -> &'static str {
        match self {
            Self::Mail => "회사 메일은 회사 관리자가 아직 승인하지 않아서 읽을 수 없다. 앱 설정의 연결에서 승인 링크를 보낼 수 있다",
            Self::Calendar => "회사 일정은 회사 관리자가 아직 승인하지 않아서 읽을 수 없다. 앱 설정의 연결에서 승인 링크를 보낼 수 있다",
        }
    }
}

/// How the sign-in stands, for the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Unregistered,
    Off,
    On,
    /// He has to sign in again.
    Expired,
    /// Nothing can be read before an administrator approves.
    Admin,
    /// A word in the file that nobody wrote here.
    Other,
}

/// Why it did not work. The words are fixed ones: they hold nothing that Microsoft or the phone has sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// It did not work; the words are for the mind.
    Trouble(&'static str),
    /// A sign-in failure for the settings. The label is empty when the card itself explains it.
    NotSignedIn(&'static str),
    /// It will not work before he, or an administrator, has done something.
    Shut(&'static str),
    /// What the Python only fell over: a token file or an answer of a shape it did not expect, a file that cannot be written.
    Failed(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotSignedIn("") => "회사 계정에서 이것을 읽지 못했다",
            Self::Trouble(words) | Self::NotSignedIn(words) | Self::Shut(words) | Self::Failed(words) => words,
        })
    }
}

impl std::error::Error for Error {}

fn shape() -> Error {
    Error::Failed("an answer of a shape that cannot be read")
}

fn disk(error: &io::Error) -> Error {
    tracing::warn!("the sign-in cannot be kept: {}", error.kind());
    Error::Failed("the sign-in cannot be kept")
}

/// The app the company has registered for Velody.
#[derive(Clone, Debug, PartialEq, Eq)]
struct App {
    client: String,
    tenant: String,
}

/// What a random value is made of: fills the bytes, `false` when it cannot.
pub type Chance = Box<dyn Fn(&mut [u8]) -> bool + Send + Sync>;

struct Inner {
    folder: PathBuf,
    chance: Chance,
    /// The sign-ins under way, by `state`.
    began: Mutex<HashMap<String, sign_in::Began>>,
    behind: Owned,
}

/// His company account, as the files of one folder keep it.
#[derive(Clone)]
pub struct Microsoft(Arc<Inner>);

impl Microsoft {
    pub fn new(folder: PathBuf, chance: Chance) -> Self {
        Self(Arc::new(Inner { folder, chance, began: Mutex::default(), behind: Owned::default() }))
    }

    /// The folder of this machine: `VELODY_MICROSOFT`, or `~/.config/velody`.
    pub fn at_home() -> Self {
        let folder = sys::env_var("VELODY_MICROSOFT").map_or_else(|_unset| sys::home_dir().join(".config/velody"), PathBuf::from);
        Self::new(folder, Box::new(|bytes| getrandom::fill(bytes).is_ok()))
    }

    /// Runs `work` to its end, whether or not the one who asked stays.
    async fn owned<T: Send + 'static, F>(&self, work: impl FnOnce(Arc<Inner>) -> F) -> Result<T, Error>
    where
        F: Future<Output = Result<T, Error>> + Send + 'static,
    {
        self.0.behind.start(work(Arc::clone(&self.0))).await.map_err(|_lost| Error::Failed("the sign-in's work was lost"))?
    }

    /// Waits for what is still under way.
    pub async fn settle(&self) {
        self.0.behind.settle().await;
    }

    pub fn state(&self) -> Result<State, Error> {
        if self.0.app().is_none() {
            return Ok(State::Unregistered);
        }
        let kept = self.0.kept();
        let word = kept.get("state").and_then(Value::as_str);
        if word == Some("on") && !kept.get("granted").map(value::truthy).ok_or_else(shape)? {
            return Ok(State::Admin);
        }
        Ok(match word {
            Some("on") => State::On,
            Some("off") => State::Off,
            Some("expired") => State::Expired,
            Some("admin") => State::Admin,
            None if !kept.contains_key("state") => State::Off,
            Some(_) | None => State::Other,
        })
    }

    pub fn account(&self) -> String {
        self.0.account()
    }

    /// Whether his `scope` can be read with this sign-in now.
    pub fn reads(&self, scope: Scope) -> Result<bool, Error> {
        let kept = self.0.kept();
        Ok(is(&kept, "on") && holds(&kept, scope)?)
    }

    /// Whether it was read here until he had to sign in again.
    pub fn lapsed(&self, scope: Scope) -> Result<bool, Error> {
        let kept = self.0.kept();
        Ok(is(&kept, "expired") && holds(&kept, scope)?)
    }

    /// What an administrator still has to approve, now that he has signed in.
    pub fn missing(&self) -> Result<Vec<Scope>, Error> {
        self.0.missing()
    }

    /// He signs out: nothing is left that could read anything.
    pub async fn forget(&self) -> Result<(), Error> {
        self.owned(|inner| async move {
            let _held = inner.alone().await?;
            remove(&inner.folder.join(KEPT))?;
            inner.began.lock().unwrap_or_else(PoisonError::into_inner).clear();
            Ok(())
        })
        .await
    }
}

fn is(kept: &Map<String, Value>, state: &str) -> bool {
    kept.get("state").and_then(Value::as_str) == Some(state)
}

/// Python's `name in kept["granted"]`.
fn holds(kept: &Map<String, Value>, scope: Scope) -> Result<bool, Error> {
    match kept.get("granted") {
        Some(Value::Array(granted)) => Ok(granted.iter().any(|one| one.as_str() == Some(scope.name()))),
        Some(Value::String(granted)) => Ok(granted.contains(scope.name())),
        Some(Value::Object(granted)) => Ok(granted.contains_key(scope.name())),
        Some(Value::Null | Value::Bool(_) | Value::Number(_)) | None => Err(shape()),
    }
}

fn remove(path: &Path) -> Result<(), Error> {
    match std::fs::remove_file(path) {
        Err(why) if why.kind() != io::ErrorKind::NotFound => Err(disk(&why)),
        Ok(()) | Err(_) => Ok(()),
    }
}

/// An app id is a UUID, a tenant a name of a domain's letters; anything else names no app and goes into no address.
fn names_an_app(app: &App) -> bool {
    let client = app.client.len() == 36
        && app.client.bytes().enumerate().all(|(at, c)| if matches!(at, 8 | 13 | 18 | 23) { c == b'-' } else { c.is_ascii_hexdigit() });
    let mut tenant = app.tenant.bytes();
    client
        && tenant.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && tenant.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
}

impl Inner {
    /// None as long as nobody has named it.
    fn app(&self) -> Option<App> {
        let cannot = |why: &str| tracing::warn!("{APP} cannot be read: {why}");
        let written = match std::fs::read_to_string(self.folder.join(APP)) {
            Ok(written) => written,
            Err(why) if why.kind() == io::ErrorKind::NotFound => return None,
            Err(why) => {
                cannot(&why.kind().to_string());
                return None;
            }
        };
        let Ok(said) = serde_json::from_str::<Value>(&written) else {
            cannot("no JSON");
            return None;
        };
        let named = |key: &str| said.get(key).map(|word| text::strip(&value::str(word)).to_owned());
        let Some((client, tenant)) = named("client_id").zip(named("tenant")) else {
            cannot("a key is missing");
            return None;
        };
        let app = App { client, tenant };
        if names_an_app(&app) {
            return Some(app);
        }
        tracing::warn!("{APP} names no app");
        None
    }

    /// One at a time, in all processes and threads, old and new: every opening of the file is a lock of its own.
    async fn alone(&self) -> Result<File, Error> {
        let folder = self.folder.clone();
        let locked = sys::blocking(move || -> io::Result<File> {
            std::fs::create_dir_all(&folder)?;
            let held = OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(folder.join(LOCK))?;
            held.lock()?;
            Ok(held)
        });
        locked.await.map_err(|_lost| Error::Failed("the lock was lost"))?.map_err(|why| disk(&why))
    }

    /// What he has signed in with, if it was with the app that is named now.
    fn kept(&self) -> Map<String, Value> {
        let written = std::fs::read_to_string(self.folder.join(KEPT)).unwrap_or_default();
        let Ok(Value::Object(kept)) = serde_json::from_str(&written) else { return Map::new() };
        let named = |key: &str, word: &str| kept.get(key).and_then(Value::as_str) == Some(word);
        match self.app() {
            Some(app) if named("client", &app.client) && named("tenant", &app.tenant) => kept,
            _ => Map::new(),
        }
    }

    fn account(&self) -> String {
        self.kept().get("account").map(value::str).unwrap_or_default()
    }

    fn missing(&self) -> Result<Vec<Scope>, Error> {
        let kept = self.kept();
        if !is(&kept, "on") {
            return Ok(Vec::new());
        }
        let mut missing = Vec::new();
        for scope in Scope::ALL {
            if !holds(&kept, scope)? {
                missing.push(scope);
            }
        }
        Ok(missing)
    }

    /// Only under the lock. It is wholly on the disk before anything uses it: the token before it is worth nothing any more.
    async fn keep(&self, app: &App, mut kept: Map<String, Value>) -> Result<Map<String, Value>, Error> {
        kept.insert("client".into(), json!(app.client));
        kept.insert("tenant".into(), json!(app.tenant));
        let mut suffix = [0_u8; 4];
        if !(self.chance)(&mut suffix) {
            return Err(Error::Failed("there is no chance"));
        }
        let part = self.folder.join(format!("{KEPT}.{:08x}", u32::from_be_bytes(suffix)));
        let (whole, folder) = (serde_json::to_vec(&kept).map_err(|_why| shape())?, self.folder.clone());
        let written = sys::blocking(move || {
            let written = (|| {
                let mut out = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
                out.write_all(&whole)?;
                out.sync_all()?;
                sys::rename_file(&part, &folder.join(KEPT))
            })();
            // Gone already when it was renamed; what failed half way leaves nothing behind.
            remove(&part).and(written.map_err(|why| disk(&why)))
        });
        written.await.map_err(|_lost| Error::Failed("the writing was lost"))??;
        Ok(kept)
    }

    /// The tokens are worth nothing any more. Whose they were, and for what, is remembered.
    async fn end(&self, app: &App, kept: &Map<String, Value>) -> Result<(), Error> {
        let mut left = Map::new();
        left.insert("state".into(), json!("expired"));
        left.insert("account".into(), kept.get("account").cloned().unwrap_or_else(|| json!("")));
        left.insert("granted".into(), kept.get("granted").cloned().unwrap_or_else(|| json!([])));
        self.keep(app, left).await.map(drop)
    }
}

/// A pattern of this module's own, compiled where it is used first.
fn pattern(pattern: &'static std::sync::LazyLock<Result<Re, velody_logic::py::re::ReError>>) -> Result<&'static Re, Error> {
    pattern.as_ref().map_err(|_why| Error::Failed("a pattern cannot be read"))
}
