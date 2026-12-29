//! What a job of the agent wants done outside its box, from `backend/agent_acts.py`. The job only proposes it. The proposal is
//! frozen the moment it is made: every value is checked, every file copied and hashed (`freeze`). The gateway words the question
//! from what is frozen (`velody_logic::agent_acts`), and after his press does exactly that (`perform`). That it is done once is the
//! job's to see to (`agent_jobs.spend`).

mod explain;
pub(crate) mod files;
mod send;

use crate::calendar::{self, Calendars, Connector};
use crate::mail::Mails;
use crate::model_choice::Models;
use crate::owned::Owned;
use crate::phone::Phones;
use crate::queue::uuid4_hex;
use crate::reach::{self, Reach};
use crate::run::{OutputData, StdinSpec};
use files::{field, list_field, text_field};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use velody_logic::agent_acts::{self as rules, Short};
use velody_logic::agent_reach::mac_path;
use velody_logic::calendars::{self, Calendar};
use velody_logic::mails::{Folder, MOST, movable};
use velody_logic::py::{date::DateTime, num::json_dumps, raised::Raised, re::Flags, re::Re, text, value};
use velody_logic::remote_phone as phone_rules;
use velody_logic::sys;

/// Why an act was not frozen or not done.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// What the agent is told is wrong with its proposal.
    Refused(String),
    /// What he has agreed to is not what is there any more; nothing was done.
    Changed(String),
    /// It was sent off, and no answer says whether it was done.
    Unsure(String),
    /// What the Python only fell over: the name of its exception, which is all he is told of it.
    Failed(&'static str),
    /// Telegram's address holds a token: a failure to reach it is named by its kind alone.
    Telegram(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(words) | Self::Changed(words) | Self::Unsure(words) => f.write_str(words),
            Self::Failed(kind) => f.write_str(kind),
            Self::Telegram(kind) => write!(f, "telegram: {kind}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rules::Error> for Error {
    fn from(why: rules::Error) -> Self {
        match why {
            rules::Error::Refused(words) => Self::Refused(words),
            rules::Error::Value => Self::Failed("ValueError"),
            rules::Error::Key => Self::Failed("KeyError"),
            rules::Error::Index => Self::Failed("IndexError"),
            rules::Error::Io(why) => Self::Failed(files::exception(&why)),
        }
    }
}

impl From<Raised> for Error {
    fn from(why: Raised) -> Self {
        match why {
            Raised::Ours(_, words) => Self::Refused(words),
            Raised::Python(kind) => Self::Failed(kind),
            Raised::Pattern(_) => Self::Failed("error"),
        }
    }
}

impl From<reach::Error> for Error {
    fn from(why: reach::Error) -> Self {
        match why {
            reach::Error::Refused(words) => Self::Refused(words),
            reach::Error::Failed(kind) => Self::Failed(kind),
        }
    }
}

/// A rule of the calendars that was broken.
fn told_wrong(why: calendars::Fault) -> Error {
    match why {
        calendars::Fault::Refused(words) => Error::Refused(words),
        calendars::Fault::Python(why) => Error::Failed(why.py_name()),
    }
}

/// What came of an act that was done, or that did less than it was asked to.
#[derive(Debug, Serialize)]
pub struct Done {
    pub text: String,
    #[serde(skip)]
    pub short: Option<Short>,
}

fn done(text: impl Into<String>) -> Result<Done, Error> {
    Ok(Done { text: text.into(), short: None })
}

/// What goes to an account of his through a connector. A refusal that comes before anything is asked is "not done"; else nobody
/// knows.
fn sure<T>(answer: Result<T, calendar::Error>) -> Result<T, Error> {
    answer.map_err(|why| match why {
        calendar::Error::Undone(words) => Error::Changed(words),
        calendar::Error::Unread(_) | calendar::Error::Microsoft(_) => Error::Unsure(rules::NOBODY_KNOWS.to_owned()),
        calendar::Error::Refused(words) => Error::Refused(words),
        // the name of what the Python falls over; a fault of ours that is told in words is its `KeyError`
        calendar::Error::Failed(kind) => Error::Failed(if kind.contains(' ') { "KeyError" } else { kind }),
    })
}

/// Where his things are.
pub struct Places {
    pub home: PathBuf,
    /// The code she runs from, which no act changes.
    pub code: PathBuf,
    /// Where the boxes of the jobs keep what they keep in memory (`agent_jobs.RUN`).
    pub run: PathBuf,
}

/// Whether he lets this calendar be read (`means.reads_company`, `means.allowed`).
pub type Allowed = Box<dyn Fn(Calendar) -> bool + Send + Sync>;

/// The kinds of act there are.
const KINDS: [&str; 18] = [
    "place",
    "move",
    "delete",
    "mail",
    "cal_add",
    "cal_change",
    "cal_delete",
    "mail_move",
    "telegram",
    "command",
    "mac_place",
    "tab_say",
    "tab_close",
    "tab_new",
    "web",
    "choose",
    "phone_use",
    "phone_step",
];

pub struct Acts<C> {
    pub places: Arc<Places>,
    pub calendars: Arc<Calendars<C>>,
    pub mails: Arc<Mails<C>>,
    pub models: Arc<Models>,
    pub reach: Reach,
    pub phones: Phones,
    pub allowed: Allowed,
    /// One proposal is frozen after the other: each has to know how much room the one before has taken, and which places it has
    /// cleared.
    freezing: tokio::sync::Mutex<()>,
    /// Acts that are under way.
    begun: Owned,
    /// One act at a time changes his files: of two on one file both would say they are done, and one text would be gone.
    changing: Arc<tokio::sync::Mutex<()>>,
}

/// Slow work on files, away from the thread that answers.
async fn aside<T: Send + 'static>(work: impl FnOnce() -> files::Result<T> + Send + 'static) -> Result<T, Error> {
    sys::blocking(work).await.map_err(|_why| Error::Failed("RuntimeError"))?.map_err(Error::from)
}

fn object(said: impl Serialize) -> Result<Map<String, Value>, Error> {
    match serde_json::to_value(said) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(Error::Failed("TypeError")),
    }
}

fn pairs<const N: usize>(fields: [(&str, Value); N]) -> Map<String, Value> {
    fields.into_iter().map(|(key, value)| (key.to_owned(), value)).collect()
}

/// `_clean(given.get(key), what, limit)`
fn cleaned(given: &Map<String, Value>, key: &str, what: &str, limit: i64) -> Result<String, Error> {
    Ok(rules::clean(&rules::given_text(given.get(key)), what, limit, false, false)?.to_owned())
}

/// Which of his two accounts; the company's when nothing is said.
fn account(given: &Map<String, Value>, key: &str) -> Result<Calendar, Error> {
    let said = Some(value::said(given, key)).filter(|said| !said.is_empty()).unwrap_or_else(|| "company".to_owned());
    Ok(match rules::account(&said, key)? {
        rules::Account::Company => Calendar::Company,
        rules::Account::Google => Calendar::Google,
    })
}

fn word(calendar: Calendar) -> &'static str {
    match calendar {
        Calendar::Company => "company",
        Calendar::Google => "google",
    }
}

/// The account a frozen act names, and what its calendar is called.
fn frozen_account(act: &Value) -> Result<(Calendar, &'static str), Error> {
    Ok(match text_field(act, "account").map_err(Error::from)? {
        "company" => (Calendar::Company, "회사 일정"),
        "google" => (Calendar::Google, "구글 일정"),
        _ => return Err(Error::Failed("KeyError")),
    })
}

fn when(given: Option<&Value>, what: &str) -> Result<DateTime, Error> {
    calendars::when(given, what).map_err(told_wrong)
}

fn now() -> Result<DateTime, Error> {
    let written =
        velody_logic::py::date::strftime_system("%Y-%m-%dT%H:%M:%S.%f", sys::wall_secs()).map_err(|_why| Error::Failed("OSError"))?;
    DateTime::fromisoformat(&written).map_err(|_why| Error::Failed("ValueError"))
}

/// `calendars.LATER` either way of now.
fn within(at: DateTime) -> Result<(), Error> {
    let now = now()?;
    let off = |days| now.add_days(days).map_err(|_why| Error::Failed("OverflowError"));
    if off(-370)?.civil() < at.civil() && at.civil() < off(370)?.civil() {
        return Ok(());
    }
    Err(Error::Refused("일 년 안의 날짜인지 확인한다".to_owned()))
}

/// A frozen string of the act, as its `str()` says it in a sentence.
fn said(act: &Value, key: &str) -> Result<String, Error> {
    Ok(value::str(field(act, key).map_err(Error::from)?))
}

impl<C: Connector> Acts<C> {
    pub fn new(
        places: Places,
        calendars: Arc<Calendars<C>>,
        mails: Arc<Mails<C>>,
        models: Arc<Models>,
        reach: Reach,
        phones: Phones,
        allowed: Allowed,
    ) -> Self {
        Self {
            places: Arc::new(places),
            calendars,
            mails,
            models,
            reach,
            phones,
            allowed,
            freezing: tokio::sync::Mutex::new(()),
            begun: Owned::default(),
            changing: Arc::default(),
        }
    }

    /// The proposal as it will be shown and done; `folder` is a new one that the box never sees, `boxes` what the box sees by
    /// the names it has for them, `read` what the job has read of his. `Refused` tells the job what is wrong with it.
    pub async fn freeze(
        &self,
        kind: &str,
        given: &Value,
        boxes: &HashMap<String, PathBuf>,
        folder: &Path,
        read: &[String],
    ) -> Result<Map<String, Value>, Error> {
        let given = given.as_object().filter(|_| KINDS.contains(&kind)).ok_or_else(|| Error::Refused(format!("그런 일은 없다: {kind}")))?;
        let _one = self.freezing.lock().await;
        let made = |why: std::io::Error| Error::Failed(files::exception(&why));
        if let Some(parent) = folder.parent() {
            fs::create_dir_all(parent).map_err(made)?;
        }
        fs::DirBuilder::new().mode(0o700).create(folder).map_err(made)?;
        let frozen = self.frozen(kind, given, boxes, folder, read).await;
        if frozen.is_err()
            && let Err(why) = fs::remove_dir_all(folder)
        {
            tracing::debug!("the folder of a refused act stays: {}", why.kind());
        }
        frozen
    }

    async fn frozen(
        &self,
        kind: &str,
        given: &Map<String, Value>,
        boxes: &HashMap<String, PathBuf>,
        folder: &Path,
        read: &[String],
    ) -> Result<Map<String, Value>, Error> {
        let mut act = Map::new();
        act.insert("id".to_owned(), uuid4_hex().map_err(|why| Error::Failed(files::exception(&why)))?.into());
        act.insert("kind".to_owned(), kind.into());
        act.insert("at".to_owned(), json!(sys::wall_secs()));
        act.insert("read".to_owned(), read.into());
        // a field of the kind that is called like one of these stands where that one stood
        act.extend(self.kind_fields(kind, given, boxes, folder).await?);
        let code = rules::programs(&mut act)?;
        if !code.is_empty() {
            let place = if act.get("where").and_then(Value::as_str) == Some("mac") { "맥" } else { "컴퓨터" };
            let about = explain::explain(&self.models, place, &code).await?;
            act.insert("about".to_owned(), about.into());
        }
        let written = Value::Object(act);
        sys::replace_file(&folder.join("act.json"), 0o666, json_dumps(&written, false, false, false).as_bytes())
            .map_err(|why| Error::Failed(files::exception(&why)))?;
        object(written)
    }

    async fn kind_fields(
        &self,
        kind: &str,
        given: &Map<String, Value>,
        boxes: &HashMap<String, PathBuf>,
        folder: &Path,
    ) -> Result<Map<String, Value>, Error> {
        Ok(match kind {
            "place" | "move" | "delete" | "mail" | "telegram" | "mac_place" => {
                let (places, kind) = (Arc::clone(&self.places), kind.to_owned());
                let (given, boxes, folder) = (given.clone(), boxes.clone(), folder.to_path_buf());
                aside(move || file_fields(&places, &kind, &given, &boxes, &folder)).await?
            }
            "cal_add" => self.cal_add(given).await?,
            "cal_change" => self.cal_change(given).await?,
            "cal_delete" => self.cal_delete(given)?,
            "mail_move" => self.mail_move(given)?,
            "command" => object(rules::command(given)?)?,
            "tab_say" => {
                let tab = self.tab(given.get("block")).await?;
                if !tab.takes_words() {
                    return Err(Error::Refused(
                        "그 탭에는 omp 같은 에이전트가 떠 있지 않아서, 거기에 쓰는 말이 명령이 될 수 있다. 명령은 command로 제안한다"
                            .to_owned(),
                    ));
                }
                let tab = object(tab)?;
                let body = rules::words(&rules::given_text(given.get("text")), "전할 말", 600)?.to_owned();
                pairs([("tab", tab.into()), ("body", body.into())])
            }
            "tab_close" => pairs([("tab", object(self.tab(given.get("block")).await?)?.into())]),
            "tab_new" => object(rules::tab_new(given)?)?,
            "web" => rules::web(given)?,
            "choose" => object(rules::choose(given)?)?,
            "phone_use" => {
                let serial = serial(given)?;
                let name = self.phones.connected().await?.remove(&serial).unwrap_or_default();
                pairs([("device", serial.into()), ("name", name.into())])
            }
            "phone_step" => {
                let serial = serial(given)?;
                let nothing = Map::new();
                let asked = match given.get("step").filter(|step| value::truthy(step)) {
                    None => &nothing,
                    Some(step) => step.as_object().ok_or(Error::Failed("AttributeError"))?,
                };
                let step = phone_rules::step(asked)?;
                let name = self.phones.connected().await?.remove(&serial).unwrap_or_default();
                let touches = self.phones.judge(&serial, &step).await?;
                pairs([
                    ("device", serial.into()),
                    ("name", name.into()),
                    ("step", object(&step)?.into()),
                    ("touches", object(&touches)?.into()),
                ])
            }
            _ => return Err(Error::Refused(format!("그런 일은 없다: {kind}"))),
        })
    }

    /// The tab of this block, as it is called now.
    async fn tab(&self, block: Option<&Value>) -> Result<rules::Tab, Error> {
        let tabs = self.reach.tabs().await?;
        let tabs = tabs
            .into_iter()
            .map(serde_json::from_value)
            .collect::<Result<Vec<rules::Tab>, _>>()
            .map_err(|_why| Error::Failed("TypeError"))?;
        Ok(rules::tab(block.and_then(Value::as_str).unwrap_or_default(), Ok(tabs))?)
    }

    /// What stands there already, for him to see before he presses; none when it was not looked at. Only the times are kept: the
    /// act lies on a disk.
    async fn busy(&self, calendar: Calendar, begins: DateTime, ends: DateTime, keep: &str) -> Result<Value, Error> {
        let asked = async {
            if !(self.allowed)(calendar) || !self.calendars.readable(calendar).await? {
                return Ok(None);
            }
            self.calendars.busy(calendar, begins, ends, keep).await.map(Some)
        };
        match asked.await {
            Ok(found) => Ok(found.map_or(Value::Null, |found| found.iter().take(5).map(|one| one.time.clone()).collect::<Vec<_>>().into())),
            Err(why) if why.unread().is_some() => Ok(Value::Null),
            Err(calendar::Error::Refused(words)) => Err(Error::Refused(words)),
            Err(calendar::Error::Microsoft(_) | calendar::Error::Unread(_) | calendar::Error::Undone(_) | calendar::Error::Failed(_)) => {
                Err(Error::Failed("KeyError"))
            }
        }
    }

    async fn cal_add(&self, given: &Map<String, Value>) -> Result<Map<String, Value>, Error> {
        let calendar = account(given, "calendar")?;
        let (begins, ends, whole) = calendars::span(given, "일정", None).map_err(told_wrong)?;
        within(begins)?;
        let title = cleaned(given, "title", "일정 제목", 150)?;
        let place = if given.get("place").is_some_and(value::truthy) { cleaned(given, "place", "장소", 120)? } else { String::new() };
        let mut what = pairs([
            ("account", word(calendar).into()),
            ("title", title.into()),
            ("place", place.into()),
            ("start", calendars::stamp(begins).into()),
            ("end", calendars::stamp(ends).into()),
            ("whole", whole.into()),
        ]);
        what.insert("busy".to_owned(), self.busy(calendar, begins, ends, "").await?);
        Ok(what)
    }

    /// The entry a mark names, and when it is now, as the job read it.
    fn entry(&self, given: &Map<String, Value>) -> Result<Entry, Error> {
        let (calendar, key, event) = self.calendars.entry(given.get("id")).map_err(|why| match why {
            calendar::Error::Refused(words) => Error::Refused(words),
            calendar::Error::Microsoft(_) | calendar::Error::Unread(_) | calendar::Error::Undone(_) | calendar::Error::Failed(_) => {
                Error::Failed("KeyError")
            }
        })?;
        let at = |of| calendars::at_of(&event, of).map_err(told_wrong);
        let (Some(begins), Some(ends)) = (at("start")?, at("end")?) else {
            return Err(Error::Refused("그 일정의 시각을 읽을 수 없어서 바꿀 수 없다".to_owned()));
        };
        let whole = event.get("isAllDay") == Some(&Value::Bool(true));
        Ok(Entry { calendar, key, event, begins, ends, whole })
    }

    async fn cal_change(&self, given: &Map<String, Value>) -> Result<Map<String, Value>, Error> {
        let entry = self.entry(given)?;
        if entry.event.get("isOrganizer") == Some(&Value::Bool(false)) {
            return Err(Error::Refused("보스가 만든 일정이 아니라서 고칠 수 없다. 초대한 사람이 바꿔야 한다고 말한다".to_owned()));
        }
        let asked = |key| given.get(key).filter(|said| value::truthy(said));
        let mut changes = Map::new();
        if asked("title").is_some() {
            changes.insert("title".to_owned(), cleaned(given, "title", "일정 제목", 150)?.into());
        }
        if asked("place").is_some() {
            changes.insert("place".to_owned(), cleaned(given, "place", "장소", 120)?.into());
        }
        if asked("start").is_some() || asked("end").is_some() {
            let (start, end) = entry.moved(asked("start"), asked("end"))?;
            let span = pairs([("start", start), ("end", end)]);
            let (then, until, day) = calendars::span(&span, "일정", None).map_err(told_wrong)?;
            within(then)?;
            changes.insert("start".to_owned(), calendars::stamp(then).into());
            changes.insert("end".to_owned(), calendars::stamp(until).into());
            if day != entry.whole {
                changes.insert("whole".to_owned(), day.into());
            }
        }
        if changes.is_empty() {
            return Err(Error::Refused("바꿀 것이 없다. title, start, end, place 가운데 바꿀 것을 적는다".to_owned()));
        }
        let busy = if changes.contains_key("start") {
            let (begins, ends) = (when(changes.get("start"), "시각")?, when(changes.get("end"), "시각")?);
            self.busy(entry.calendar, begins, ends, &entry.key).await?
        } else {
            Value::Null
        };
        let mut act = entry.told()?;
        act.insert("changes".to_owned(), changes.into());
        act.insert("people".to_owned(), entry.people()?.into());
        act.insert("recurring".to_owned(), entry.recurring().into());
        act.insert("busy".to_owned(), busy);
        Ok(act)
    }

    fn cal_delete(&self, given: &Map<String, Value>) -> Result<Map<String, Value>, Error> {
        let entry = self.entry(given)?;
        let mut act = entry.told()?;
        act.insert("people".to_owned(), entry.people()?.into());
        act.insert("mine".to_owned(), (entry.event.get("isOrganizer") != Some(&Value::Bool(false))).into());
        act.insert("recurring".to_owned(), entry.recurring().into());
        Ok(act)
    }

    fn mail_move(&self, given: &Map<String, Value>) -> Result<Map<String, Value>, Error> {
        let ids = given.get("ids").and_then(Value::as_array).filter(|ids| !ids.is_empty() && ids.len() <= MOST);
        let to = value::said(given, "to");
        let ids = ids.ok_or_else(|| Error::Refused(format!("ids에 옮길 메일의 id를 {MOST}개까지 적는다")))?;
        let folder = folder(&to)
            .ok_or_else(|| Error::Refused("to는 trash(휴지통, 지우기), archive(보관함), spam(스팸함) 가운데 하나다".to_owned()))?;
        let mut named: Vec<String> = Vec::new();
        for id in ids.iter().map(value::str) {
            if !named.contains(&id) {
                named.push(id);
            }
        }
        let found = named.into_iter().map(|id| self.mails.seen(&id.into())).collect::<Result<Vec<_>, _>>()?;
        let ids: Vec<String> = found.iter().map(|one| one.get("id").map_or_else(String::new, value::str)).collect();
        movable(ids.iter().map(String::as_str), folder)?;
        Ok(pairs([("to", to.into()), ("mails", found.into())]))
    }

    /// [`Acts::perform`] as a task of its own: what has begun goes on when the one who waits for it has left, as the Python's
    /// thread does. Nothing is heard of a task that was lost.
    pub fn begin(self: &Arc<Self>, act: Value, folder: PathBuf, before: PathBuf) -> oneshot::Receiver<Result<Done, Error>>
    where
        C: Send + Sync + 'static,
    {
        let acts = Arc::clone(self);
        self.begun.start(async move { acts.perform(&act, &folder, &before).await })
    }

    /// Does a frozen act; `before` keeps what it replaces.
    pub async fn perform(&self, act: &Value, folder: &Path, before: &Path) -> Result<Done, Error> {
        let kind = field(act, "kind").map_err(Error::from)?.as_str().ok_or(Error::Failed("KeyError"))?;
        // held until the work is done: it goes with the work, which goes on when nobody waits for it any more
        let changing = match kind {
            "place" | "move" | "delete" => Some(Arc::clone(&self.changing).lock_owned().await),
            _ => None,
        };
        match kind {
            "place" => {
                let (places, act) = (Arc::clone(&self.places), act.clone());
                let (folder, before) = (folder.to_path_buf(), before.to_path_buf());
                aside(move || {
                    let _one = changing;
                    files::do_place(&places, &act, &folder, &before)
                })
                .await
            }
            "move" => {
                let (places, act) = (Arc::clone(&self.places), act.clone());
                aside(move || {
                    let _one = changing;
                    files::do_move(&places, &act)
                })
                .await
            }
            "delete" => self.delete(act).await,
            "cal_add" => self.do_cal_add(act).await,
            "cal_change" => {
                let (calendar, title) = frozen_account(act)?;
                let changes = field(act, "changes").map_err(Error::from)?.as_object().ok_or(Error::Failed("TypeError"))?;
                let key = text_field(act, "key").map_err(Error::from)?;
                sure(self.calendars.change(calendar, key, changes).await)?;
                done(format!("{title}을 고쳤다: {}", said(act, "title")?))
            }
            "cal_delete" => {
                let (calendar, title) = frozen_account(act)?;
                sure(self.calendars.rid(calendar, text_field(act, "key").map_err(Error::from)?).await)?;
                done(format!("{title}에서 지웠다: {}, {}", said(act, "title")?, said(act, "at")?))
            }
            "mail_move" => self.do_mail_move(act).await,
            "mail" => send::mail(self, act, folder).await,
            "telegram" => send::telegram(&self.places, act, folder).await,
            "command" => self.command(act, folder).await,
            "mac_place" => self.mac_place(act, folder).await,
            "web" => done("찾아봐도 된다"),
            "phone_use" => done("조작해도 된다"),
            "phone_step" => self.phone_step(act).await,
            "tab_say" => {
                let tab = field(act, "tab").map_err(Error::from)?;
                self.same_tab(tab).await?;
                let (session, block) = (said(tab, "session_id")?, said(tab, "block")?);
                self.reach.rex(&["send", "-s", &session, "-b", &block, "--submit", "--", &said(act, "body")?]).await?;
                done("전했다")
            }
            "tab_close" => {
                let tab = field(act, "tab").map_err(Error::from)?;
                self.same_tab(tab).await?;
                let (session, block) = (said(tab, "session_id")?, said(tab, "block")?);
                self.reach.rex(&["block", "close", "-s", &session, &block]).await?;
                done("닫았다")
            }
            "tab_new" => {
                let name = said(act, "name")?;
                let body = field(act, "body").map_err(Error::from)?;
                let mut argv = vec!["session", "new", &name];
                let body_said = value::str(body);
                if value::truthy(body) {
                    argv.extend(["--keep-open", "--", "omp", &body_said]);
                }
                self.reach.rex(&argv).await?;
                done("만들었다")
            }
            _ => Err(Error::Failed("KeyError")),
        }
    }

    /// The tab he was asked about, with the same program in it: what it was told or is closed for may be gone, and a shell be left.
    async fn same_tab(&self, was: &Value) -> Result<(), Error> {
        // frozen before the program in a tab was looked at
        if was.is_object() && was.get("program").is_none() {
            return Err(Error::Changed("벨로디가 새 버전으로 바뀌기 전에 물은 것이라 하지 않았다. 다시 제안한다".to_owned()));
        }
        let now = object(self.tab(Some(field(was, "block").map_err(Error::from)?)).await?)?;
        if now.get("session_id") != Some(field(was, "session_id").map_err(Error::from)?) || now.get("program") != was.get("program") {
            return Err(Error::Changed("탭이 달라졌다".to_owned()));
        }
        Ok(())
    }

    async fn delete(&self, act: &Value) -> Result<Done, Error> {
        let (places, frozen) = (Arc::clone(&self.places), act.clone());
        let (paths, said) = aside(move || files::check_delete(&places, &frozen)).await?;
        let mut argv: Vec<OsString> = ["gio", "trash", "--"].map(OsString::from).into();
        argv.extend(paths);
        let ran = reach::captured(argv, StdinSpec::Null, Duration::from_secs(600))
            .await
            .map_err(|why| Error::Failed(reach::child_failed(&why)))?;
        if !ran.exit.ok() {
            return Err(Error::Failed("CalledProcessError"));
        }
        Ok(said)
    }

    async fn do_cal_add(&self, act: &Value) -> Result<Done, Error> {
        let account = field(act, "account").map_err(Error::from)?;
        let mut what = Map::new();
        for key in ["title", "place", "start", "end", "whole"] {
            what.insert(key.to_owned(), field(act, key).map_err(Error::from)?.clone());
        }
        let calendar = if account == "company" { Calendar::Company } else { Calendar::Google };
        sure(self.calendars.put(calendar, &what).await)?;
        let (begins, ends) = (when(what.get("start"), "시작")?, when(what.get("end"), "끝")?);
        let at = calendars::told_at(begins, ends, what.get("whole").is_some_and(value::truthy)).map_err(told_wrong)?;
        let (_, title) = frozen_account(act)?;
        done(format!("{title}에 넣었다: {}, {at}", said(act, "title")?))
    }

    async fn do_mail_move(&self, act: &Value) -> Result<Done, Error> {
        let mails = list_field(act, "mails").map_err(Error::from)?;
        let ids = mails.iter().map(|one| text_field(one, "id")).collect::<files::Result<Vec<_>>>().map_err(Error::from)?;
        let to = folder(text_field(act, "to").map_err(Error::from)?).ok_or(Error::Failed("KeyError"))?;
        let missed = sure(self.mails.move_to(&ids, to).await)?;
        let (text, short) = rules::mail_moved(ids.len(), missed, to);
        Ok(Done { text, short })
    }

    /// The line that was explained to him, as it stood then. What lies in the boxes of the jobs, and in his folders, where they
    /// may lay new files without a press, is out of its reach: it can run nothing he was not shown.
    async fn command(&self, act: &Value, folder: &Path) -> Result<Done, Error> {
        let command = said(act, "command")?;
        let ran = if field(act, "where").map_err(Error::from)? == "mac" {
            self.reach.mac(&command, Duration::from_secs(600), StdinSpec::Null).await?
        } else {
            let state = folder.ancestors().nth(4).ok_or(Error::Failed("IndexError"))?;
            let mut shut = vec![state.to_path_buf()];
            if self.places.run.is_dir() {
                shut.push(self.places.run.clone());
            }
            shut.extend(rules::FOLDERS.iter().map(|name| self.places.home.join(name)).filter(|folder| folder.is_dir()));
            // The files of a box can be had through its processes, too; only a line that does nothing but end some sees them.
            let ends = Re::new(r"(?:kill|pkill|killall)(?: [\w.:/=-]+)+", Flags::EMPTY).map_err(|_why| Error::Failed("error"))?;
            let ends = ends.fullmatch(&command).map_err(|_why| Error::Failed("error"))?.is_some();
            let mut argv: Vec<OsString> = ["bwrap", "--dev-bind", "/", "/"].map(OsString::from).into();
            if !ends {
                argv.extend(["--unshare-pid", "--proc", "/proc"].map(OsString::from));
            }
            for place in shut {
                for part in ["--tmpfs".into(), place.clone().into_os_string(), "--remount-ro".into(), place.into_os_string()] {
                    argv.push(part);
                }
            }
            argv.extend(["--chdir".into(), self.places.home.clone().into_os_string()]);
            argv.extend(["--die-with-parent", "bash", "-lc", &command].map(OsString::from));
            reach::captured(argv, StdinSpec::Null, Duration::from_secs(600))
                .await
                .map_err(|why| Error::Failed(reach::child_failed(&why)))?
        };
        let mut out = reach::bytes(ran.stdout);
        out.append(&mut reach::bytes(ran.stderr));
        let (text, short) = rules::command_ended(ran.exit.python_rc(), &out);
        Ok(Done { text, short })
    }

    async fn mac_place(&self, act: &Value, folder: &Path) -> Result<Done, Error> {
        let file = list_field(act, "files").map_err(Error::from)?.first().ok_or(Error::Failed("IndexError"))?.clone();
        let folder = folder.to_path_buf();
        let source = aside(move || files::frozen(&file, &folder)).await?;
        let target = mac_path(text_field(act, "to").map_err(Error::from)?)?;
        let lost = || {
            Error::Unsure(
                "맥에 닿지 않았거나 도중에 줄이 끊겼다. 파일이 놓였는지 모른다. 반만 놓였을 수도 있다. 다시 하지 말고, 보스에게 맥에서 확인해 달라고 한다"
                    .to_owned(),
            )
        };
        let ran =
            match self.reach.mac(&format!("set -C; echo began; cat > {target}"), Duration::from_secs(900), StdinSpec::File(source)).await {
                Err(reach::Error::Failed("TimeoutExpired")) => return Err(lost()),
                ran => ran?,
            };
        // ssh's own: the line broke. Without that word the Mac was never reached
        if ran.exit.python_rc() == 255
            && matches!(&ran.stdout, Some(OutputData::Bytes(said) | OutputData::OsBytes(said)) if said.starts_with(b"began"))
        {
            return Err(lost());
        }
        if !ran.exit.ok() {
            return Err(Error::Changed("맥에 닿지 않거나 그 자리에 이미 파일이 있다".to_owned()));
        }
        done("맥에 놓았다")
    }

    async fn phone_step(&self, act: &Value) -> Result<Done, Error> {
        let device = text_field(act, "device").map_err(Error::from)?;
        let step: phone_rules::Step =
            serde_json::from_value(field(act, "step").map_err(Error::from)?.clone()).map_err(|_why| Error::Failed("KeyError"))?;
        self.phones.reach(device).await?;
        let now = Value::Object(object(&self.phones.judge(device, &step).await?)?);
        if &now != field(act, "touches").map_err(Error::from)? {
            return Err(Error::Changed("그사이 폰의 화면이 바뀌었다. 화면을 다시 본다".to_owned()));
        }
        match self.phones.perform(device, &step).await {
            Ok(()) => done("폰에서 했다"),
            Err(reach::Error::Refused(_)) => Err(Error::Unsure("폰에 보냈는데 답이 없다. 됐는지 화면을 보고 확인한다".to_owned())),
            Err(why) => Err(why.into()),
        }
    }
}

/// The phone an act is about.
fn serial(given: &Map<String, Value>) -> Result<String, Error> {
    Ok(phone_rules::named(&value::said(given, "device"))?.to_owned())
}

fn folder(word: &str) -> Option<Folder> {
    Some(match word {
        "trash" => Folder::Trash,
        "archive" => Folder::Archive,
        "spam" => Folder::Spam,
        _ => return None,
    })
}

/// An entry of his calendar, as the job read it.
struct Entry {
    calendar: Calendar,
    key: String,
    event: Map<String, Value>,
    begins: DateTime,
    ends: DateTime,
    whole: bool,
}

impl Entry {
    /// The start and end it gets, of what was said of them.
    fn moved(&self, start: Option<&Value>, end: Option<&Value>) -> Result<(Value, Value), Error> {
        let stamp = |at: DateTime| {
            let written = calendars::stamp(at);
            Value::String(if self.whole { written.chars().take(10).collect() } else { written })
        };
        let start = start.cloned().unwrap_or_else(|| stamp(self.begins));
        let end = match end {
            Some(end) => end.clone(),
            None => {
                let begins = when(Some(&start), "일정의 시작")?;
                let to_hour = self.whole && value::str(&start).contains('T'); // a day that becomes an hour
                let length = if to_hour {
                    jiff::SignedDuration::from_secs(3600)
                } else {
                    self.ends.civil().duration_since(self.begins.civil()) // it stays as long as it was
                };
                let later = begins.civil().checked_add(length).map_err(|_why| Error::Failed("OverflowError"))?;
                let later = DateTime::naive(later).map_err(|_why| Error::Failed("OverflowError"))?;
                if to_hour { calendars::stamp(later).into() } else { stamp(later) }
            }
        };
        Ok((start, end))
    }

    /// What every act on an entry says of it.
    fn told(&self) -> Result<Map<String, Value>, Error> {
        Ok(pairs([
            ("account", word(self.calendar).into()),
            ("key", self.key.as_str().into()),
            ("title", calendars::told(&self.event).map_err(told_wrong)?.into()),
            ("at", calendars::told_at(self.begins, self.ends, self.whole).map_err(told_wrong)?.into()),
        ]))
    }

    fn people(&self) -> Result<usize, Error> {
        match self.event.get("attendees").filter(|people| value::truthy(people)) {
            None => Ok(0),
            Some(Value::Array(people)) => Ok(people.len()),
            Some(Value::String(people)) => Ok(text::len_chars(people)),
            Some(Value::Object(people)) => Ok(people.len()),
            Some(_) => Err(Error::Failed("TypeError")),
        }
    }

    fn recurring(&self) -> bool {
        self.event.get("recurring").is_some_and(value::truthy)
    }
}

/// The acts that copy or count files.
fn file_fields(
    places: &Places,
    kind: &str,
    given: &Map<String, Value>,
    boxes: &HashMap<String, PathBuf>,
    folder: &Path,
) -> files::Result<Map<String, Value>> {
    let attached = |given: Option<&Value>, limit, shown| files::attached(places, boxes, given, folder, limit, shown);
    Ok(match kind {
        "place" => files::freeze_place(places, given, boxes, folder)?,
        "move" => files::freeze_move(places, given, folder)?,
        "delete" => files::freeze_delete(places, given)?,
        "mail" => {
            let mail = rules::mail(given)?;
            let mut act = object(&mail)?;
            act.insert("files".to_owned(), attached(given.get("files"), rules::MAIL_FILES, false)?.into());
            act
        }
        "telegram" => {
            let body = rules::telegram(given)?;
            pairs([("body", body.into()), ("files", attached(given.get("files"), rules::TELEGRAM_FILES, false)?.into())])
        }
        _ => {
            let to = cleaned(given, "to", "경로", 300)?;
            mac_path(&to)?;
            let own = Re::new(r"^(?:~|/Users/[^/]+)/", Flags::EMPTY).map_err(|_why| Error::Failed("error"))?;
            let to = format!("~/{}", own.sub("", &to).map_err(|_why| Error::Failed("error"))?);
            let from = Value::Array(vec![given.get("from").cloned().unwrap_or(Value::Null)]);
            pairs([("to", to.into()), ("files", attached(Some(&from), rules::MAC_FILES, true)?.into())])
        }
    })
}
