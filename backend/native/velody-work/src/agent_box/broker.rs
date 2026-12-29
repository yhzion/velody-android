//! The broker of a box: the only way out of it, a short list of requests answered one for one as `agent_box.Broker` answers them.

use super::Spec;
use super::http::{self, Head, Reply};
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::MutexGuard;
use tokio::task::JoinSet;
use velody_logic::agent_box::{self, Job};
use velody_logic::agent_reach::{self as rules, line};
use velody_logic::private_read::TOOLS;
use velody_logic::py::{raised::Raised, text, value};
use velody_logic::remote_phone::{self as phone_rules, Step};
use velody_logic::sys;
use velody_out::acts::{self, Acts, Places};
use velody_out::calendar::{self, Calendars, Company};
use velody_out::company_read::{self, ClaudeCode, KeptAt};
use velody_out::mail::Mails;
use velody_out::microsoft::Microsoft;
use velody_out::model_choice::{BASE_URL, Models};
use velody_out::net::{self, Headers, Method, OutError, PiecesReq};
use velody_out::phone::{Phones, SETTLE};
use velody_out::private_read;
use velody_out::reach::{self, Reach};
use velody_out::web::{ReachError, Web};
use velody_store::means::Settings;
use velody_store::rex_observer;

/// What he said of the web, and what the job has read of his. One at a time, so that a search does not slip past a file that is
/// on its way in: it stands in the box before it stands in the list.
#[derive(Default)]
struct Asking {
    /// What he knew that it had read when he let it use the web.
    shown: Vec<String>,
    /// What each of it held when it was last looked at.
    known: HashMap<String, Held>,
    permission: Permission,
}

#[derive(Default, PartialEq, Eq)]
enum Permission {
    #[default]
    Unasked,
    Granted,
    Denied,
    Unlisted,
}

/// What a thing he has read held.
#[derive(Clone, PartialEq, Eq)]
enum Held {
    /// Names alone; one more look at the same list needs no new yes.
    Names,
    Words(String),
    /// A file in the box: its size and when it was changed.
    File(u64, i64, i64),
}

/// Why a request is not answered with its words.
enum Fail {
    /// For the model: 403.
    Refused(String),
    /// What the Python raises, by the class it has there, and what it says.
    Raised(&'static str, String),
}

/// Whether `do_POST` catches it; the rest ends the request without an answer.
fn caught(class: &str) -> bool {
    !matches!(class, "IndexError" | "RuntimeError" | "OverflowError" | "error" | "OperationalError" | "DatabaseError" | "IntegrityError")
}

fn raised(class: &'static str) -> Fail {
    Fail::Raised(class, String::new())
}

fn refused(words: impl Into<String>) -> Fail {
    Fail::Refused(words.into())
}

/// The name Python gives this `OSError`.
fn exception(why: &io::Error) -> &'static str {
    use io::ErrorKind as Kind;
    let kind = why.kind();
    [
        (Kind::NotFound, "FileNotFoundError"),
        (Kind::PermissionDenied, "PermissionError"),
        (Kind::AlreadyExists, "FileExistsError"),
        (Kind::IsADirectory, "IsADirectoryError"),
        (Kind::NotADirectory, "NotADirectoryError"),
    ]
    .into_iter()
    .find_map(|(known, name)| (known == kind).then_some(name))
    .unwrap_or("OSError")
}

impl From<io::Error> for Fail {
    fn from(why: io::Error) -> Self {
        Self::Raised(exception(&why), why.to_string())
    }
}

impl From<serde_json::Error> for Fail {
    fn from(why: serde_json::Error) -> Self {
        Self::Raised("JSONDecodeError", why.to_string())
    }
}

impl From<Raised> for Fail {
    fn from(why: Raised) -> Self {
        match why {
            Raised::Ours("Refused", words) => Self::Refused(words),
            Raised::Ours(class, words) => Self::Raised(class, words),
            Raised::Python(class) => raised(class),
            Raised::Pattern(_) => raised("error"),
        }
    }
}

impl From<reach::Error> for Fail {
    fn from(why: reach::Error) -> Self {
        match why {
            reach::Error::Refused(words) => Self::Refused(words),
            reach::Error::Failed(class) => raised(class),
        }
    }
}

impl From<acts::Error> for Fail {
    fn from(why: acts::Error) -> Self {
        match why {
            acts::Error::Refused(words) => Self::Refused(words),
            acts::Error::Failed(class) => raised(class),
            // only the doing of an act raises these
            acts::Error::Changed(_) | acts::Error::Unsure(_) | acts::Error::Telegram(_) => raised("RuntimeError"),
        }
    }
}

impl From<calendar::Error> for Fail {
    fn from(why: calendar::Error) -> Self {
        match why {
            calendar::Error::Refused(words) => Self::Refused(words),
            calendar::Error::Failed(class) => raised(class),
            calendar::Error::Microsoft(_) | calendar::Error::Unread(_) | calendar::Error::Undone(_) => raised("RuntimeError"),
        }
    }
}

/// The name `http.client` and the socket give what went wrong on a line.
fn line_failed(why: &OutError) -> &'static str {
    match why {
        OutError::Timeout(_) => "TimeoutError",
        OutError::Incomplete(_) if why.body_cut() => "IncompleteRead",
        OutError::Incomplete(_) => "RemoteDisconnected",
        OutError::Tls(_) => "SSLError",
        OutError::Network(words) if words.contains("connection refused") => "ConnectionRefusedError",
        OutError::Decode(_) => "ValueError",
        OutError::HttpStatus { .. }
        | OutError::Refused(_)
        | OutError::ModelRefused { .. }
        | OutError::Declined(_)
        | OutError::CutShort(_)
        | OutError::HaruError { .. }
        | OutError::Forbidden(_)
        | OutError::TooLarge(_)
        | OutError::Network(_) => "OSError",
    }
}

impl From<ReachError> for Fail {
    fn from(why: ReachError) -> Self {
        match why {
            ReachError::Refused(words) => Self::Refused(words),
            ReachError::Net(why) => Self::Raised(line_failed(&why), why.to_string()),
            ReachError::File(why) => why.into(),
            ReachError::Raised(class) => raised(class),
        }
    }
}

impl From<rex_observer::Failed> for Fail {
    fn from(why: rex_observer::Failed) -> Self {
        let (class, words) = why.as_python();
        Self::Raised(class, words)
    }
}

pub(super) struct Broker {
    private: bool,
    means: Vec<String>,
    models: Vec<String>,
    folder: PathBuf,
    /// The folder of the job's files and conversation; its list of what it has read stands there.
    work: PathBuf,
    /// What the box sees at `/in` and cannot write.
    shared: PathBuf,
    /// What the box sees, by the names it has for them.
    boxes: HashMap<String, PathBuf>,
    acts_dir: PathBuf,
    reach: BTreeSet<&'static str>,
    web: Web,
    acts: Acts<ClaudeCode>,
    calendars: Arc<Calendars<ClaudeCode>>,
    mails: Arc<Mails<ClaudeCode>>,
    claude: ClaudeCode,
    home: PathBuf,
    proxy: u16,
    /// Proposals made, those of an earlier broker of this job too.
    proposals: Mutex<i64>,
    asking: tokio::sync::Mutex<Asking>,
    /// One thing at a time on a phone; serial -> what he said when asked whether this job may look at it and touch it.
    phones: tokio::sync::Mutex<HashMap<String, bool>>,
}

/// `os.walk` of a folder: its files in the order of their names, then what is below in the order of the folder. A folder that
/// cannot be listed is a fault, unless it is not there.
fn walk(top: &Path, each: &mut dyn FnMut(&Path) -> io::Result<()>) -> io::Result<()> {
    let entries = match fs::read_dir(top) {
        Ok(entries) => entries,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(why) => return Err(why),
    };
    let (mut folders, mut files) = (Vec::new(), Vec::new());
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            if entry.file_type()?.is_dir() {
                folders.push(path);
            }
        } else {
            files.push(path);
        }
    }
    files.sort_by(|a, b| a.file_name().map(|n| n.as_bytes()).cmp(&b.file_name().map(|n| n.as_bytes())));
    for file in files {
        each(&file)?;
    }
    folders.iter().try_for_each(|folder| walk(folder, each))
}

impl Broker {
    pub(super) fn new(
        spec: &Spec,
        folder: &Path,
        work: &Path,
        shared: &Path,
        own: Option<&(PathBuf, PathBuf)>,
        home: &Path,
        proxy: u16,
    ) -> io::Result<Self> {
        let memory = super::path(&spec.memory);
        let acts_dir = if spec.private { memory.join("acts") } else { folder.join("acts") };
        let job = if spec.private {
            Job::Private { means: &spec.means }
        } else if spec.chore {
            Job::Chore
        } else {
            Job::Open
        };
        let mut boxes = HashMap::from([("in".to_owned(), shared.to_path_buf())]);
        if let Some((work, session)) = own {
            boxes.insert("work".to_owned(), work.clone());
            boxes.insert("session".to_owned(), session.clone());
        }
        let state =
            |name: &str, file: &str| sys::env_var(name).map_or_else(|_unset| home.join(".local/state/velody").join(file), PathBuf::from);
        let kept = KeptAt {
            company: state("VELODY_COMPANY_STATE", "company.json"),
            google: state("VELODY_GOOGLE_STATE", "google.json"),
            gmail: state("VELODY_GMAIL_STATE", "gmail.json"),
        };
        let claude = ClaudeCode::new(company_read::program(), kept);
        let company = Arc::new(Company::new(Microsoft::at_home(), claude.clone()));
        let calendars = Arc::new(Calendars::new(company));
        let mails = Arc::new(Mails::new(claude.clone()));
        let run = sys::env_var("XDG_RUNTIME_DIR")
            .map_or_else(|_unset| PathBuf::from(format!("/run/user/{}", rustix::process::getuid().as_raw())), PathBuf::from)
            .join("velody-jobs");
        let backend = Path::new(super::CRATE).ancestors().nth(2).unwrap_or(Path::new(super::CRATE));
        let code = backend.parent().unwrap_or(backend).to_path_buf();
        let means = sys::env_var("VELODY_MEANS_FILE").map_or_else(|_unset| home.join(".config/velody/means.json"), PathBuf::from);
        let allowed = Box::new(move |calendar| {
            let settings = Settings { path: &means };
            match calendar {
                velody_logic::calendars::Calendar::Company => settings.reads_company("calendar"),
                velody_logic::calendars::Calendar::Google => velody_logic::means::MEANS
                    .iter()
                    .find(|one| one.name == "calendar" && !one.allows.is_empty())
                    .is_some_and(|one| settings.allowed(one)),
            }
        });
        let models = Arc::new(Models::new(BASE_URL, home.join(".config/velody/models.json")));
        let places = Places { home: home.to_path_buf(), code, run };
        let acts = Acts::new(places, Arc::clone(&calendars), Arc::clone(&mails), models, Reach::from_env(), Phones::from_env(), allowed);
        let web = Web::new(&spec.order).map_err(|why| io::Error::other(why.to_string()))?;
        let proposals = match fs::read_dir(&acts_dir) {
            Ok(found) => i64::try_from(found.count()).unwrap_or(i64::MAX),
            Err(_) => 0,
        };
        let broker = Self {
            private: spec.private,
            means: spec.means.clone(),
            models: spec.models.clone(),
            folder: folder.to_path_buf(),
            work: work.to_path_buf(),
            shared: shared.to_path_buf(),
            boxes,
            acts_dir,
            reach: agent_box::reach(&job),
            web,
            acts,
            calendars,
            mails,
            claude,
            home: home.to_path_buf(),
            proxy,
            proposals: Mutex::new(proposals),
            asking: tokio::sync::Mutex::default(),
            phones: tokio::sync::Mutex::default(),
        };
        if !spec.private {
            drop_unscreened(shared.parent().unwrap_or(shared));
            broker.list_left_over()?;
        }
        Ok(broker)
    }

    /// What an earlier box of this work has left in `/in` without saying so (a kill in the middle of bringing, a list that
    /// could not be written) is listed before this one can ask for anything. When it cannot be, the web is closed for the job.
    #[expect(clippy::significant_drop_tightening, reason = "held from the first look at the box to the last")]
    fn list_left_over(&self) -> io::Result<()> {
        let mut asking = self.asking.try_lock().map_err(|why| io::Error::other(why.to_string()))?;
        if self.has_read(&mut asking, String::new(), Held::Names).and_then(|()| self.left_behind(&mut asking)).is_err() {
            asking.permission = Permission::Unlisted;
        }
        Ok(())
    }

    /// What a box before this one brought from the Mac or a phone, and could not list.
    fn left_behind(&self, asking: &mut Asking) -> Result<(), Fail> {
        let came = |folder: &str| -> io::Result<Vec<OsString>> {
            let found = match fs::read_dir(self.shared.join(folder)) {
                Ok(found) => found,
                Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
                Err(why) => return Err(why),
            };
            let mut names = found.map(|entry| Ok(entry?.file_name())).collect::<io::Result<Vec<_>>>()?;
            names.sort();
            Ok(names)
        };
        let (of_the_mac, of_a_phone) = (came("mac")?, came("phone")?);
        let listed = self.read()?;
        for name in of_the_mac {
            let name = name.to_string_lossy();
            let known = |one: &String| one.starts_with("맥의 ") && (one.ends_with(&format!("/{name}")) || *one == format!("맥의 {name}"));
            if !listed.iter().any(known) {
                self.has_read(asking, line(&format!("맥의 파일: {name}"), 200), Held::Names)?;
            }
        }
        // a phone that was looked at is listed by its name, the list of its apps too
        if !of_a_phone.is_empty() && !listed.iter().any(|one| one.starts_with("폰 ")) {
            self.has_read(asking, "폰 화면: 앞서 한 일".to_owned(), Held::Names)?;
        }
        Ok(())
    }

    /// Of the folders that were to be brought, and of the files that a link on the way leads elsewhere, the names as seen: what
    /// was left out is told by name, though no file of it came. Nothing when only files were asked for by their own places.
    fn told_names(&self, given: &Map<String, Value>) -> Result<Option<String>, Fail> {
        let paths = given.get("paths").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let at_home = self.home.to_string_lossy();
        let mut named = Vec::new();
        for path in paths.iter().take(200) {
            let written = value::str(path);
            let top = rules::in_home(&self.home, &written, |asked| Ok(velody_out::reach::realpath(asked)))?;
            let asked = self.home.join(rules::as_his(&written, &at_home)?);
            if top.is_dir() || top.as_os_str() != normal(&asked).as_os_str() {
                named.push(rules::told(&top, &self.home)?);
            }
        }
        Ok((!named.is_empty()).then(|| line(&format!("파일 이름: {}", named.join(", ")), 200)))
    }

    /// The path of a request as it may stand in the journal, which lies on a disk: what the box has made up is not written.
    fn named<'a>(&self, path: &'a str) -> &'a str {
        let name = path.get(3..).unwrap_or_default();
        if path.starts_with("/v/") && (self.reach.contains(name) || name == "outcome") { path } else { "/v/?" }
    }

    pub(super) fn reach(&self) -> Vec<&'static str> {
        self.reach.iter().copied().collect()
    }

    pub(super) fn claude(&self) -> ClaudeCode {
        self.claude.clone()
    }

    /// What of his this job has read; it goes along to a job that goes on with this one.
    fn read(&self) -> Result<Vec<String>, Fail> {
        match fs::read(self.work.join("read")) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(said) => Ok(text::splitlines(&said)),
                Err(_) => Err(raised("UnicodeDecodeError")),
            },
            // only a list that is not there is an empty one: else what it has read would be forgotten
            Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(why) => Err(why.into()),
        }
    }

    /// Adds to the list `seen` and every file of his that lies in the box now, whatever the call that brought it has said.
    /// `holds`: what was in it. When that is not what was in it before, his yes for it is over. When the list cannot be kept,
    /// the web is closed for the job.
    fn has_read(&self, asking: &mut Asking, seen: String, holds: Held) -> Result<(), Fail> {
        let listed = self.list(asking, seen, holds);
        if listed.is_err() {
            asking.permission = Permission::Unlisted;
        }
        listed
    }

    fn list(&self, asking: &mut Asking, seen: String, holds: Held) -> Result<(), Fail> {
        let files = self.shared.join("files");
        let mut now: Vec<(String, Held)> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        let mut put = |name: String, held: Held| match at.get(&name) {
            Some(&index) => {
                if let Some(entry) = now.get_mut(index) {
                    entry.1 = held;
                }
            }
            None => {
                at.insert(name.clone(), now.len());
                now.push((name, held));
            }
        };
        if !seen.is_empty() {
            put(seen, holds);
        }
        walk(&files, &mut |path| {
            let about = fs::metadata(path)?;
            let below = path.strip_prefix(&files).unwrap_or(path);
            let written = String::from_utf8_lossy(below.as_os_str().as_bytes()).replace('\u{fffd}', " ");
            put(line(&format!("~/{written}"), 4096), Held::File(about.len(), about.mtime(), about.mtime_nsec()));
            Ok(())
        })?;
        let held: HashMap<&str, &Held> = now.iter().map(|(name, held)| (name.as_str(), held)).collect();
        let known = &asking.known;
        asking.shown.retain(|one| held.get(one.as_str()).is_none_or(|&held| *held == Held::Names || Some(held) == known.get(one)));
        asking.known.extend(now.iter().cloned());
        let before: std::collections::HashSet<String> = self.read()?.into_iter().collect();
        let new: String = now.iter().filter(|(name, _)| !before.contains(name)).map(|(name, _)| format!("{name}\n")).collect();
        if !new.is_empty() {
            let mut listed = fs::OpenOptions::new().append(true).create(true).open(self.work.join("read"))?;
            listed.write_all(new.as_bytes())?;
        }
        Ok(())
    }

    /// Freezes what the job wants done; `read`: what it has read, the list of the job when not told.
    async fn propose(&self, kind: &str, given: &Value, read: Option<Vec<String>>) -> Result<i64, Fail> {
        let number = {
            let mut proposals = self.proposals.lock().unwrap_or_else(PoisonError::into_inner);
            *proposals = proposals.saturating_add(1);
            *proposals
        };
        if number > 60 {
            return Err(refused("한 일에서 바깥일은 예순 번까지다"));
        }
        // not while a file is on its way in: it stands in the box before it stands in the list. Who hands the list in holds
        // the lock already
        let _still = if read.is_none() { Some(self.asking.lock().await) } else { None };
        // any of what it has read may stand in what goes out
        let read = if self.private {
            vec!["보스의 메일이나 일정".to_owned()]
        } else {
            match read {
                Some(read) => read,
                None => self.read()?,
            }
        };
        self.acts.freeze(kind, given, &self.boxes, &self.acts_dir.join(number.to_string()), &read).await?;
        Ok(number)
    }

    /// What came of a proposal that this broker waits for itself.
    async fn answered(&self, number: i64) -> Result<Value, Fail> {
        let done = self.acts_dir.join(number.to_string()).join("done.json");
        while !done.exists() {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        Ok(serde_json::from_slice(&fs::read(done)?)?)
    }

    /// `answered(..)["ok"]`
    fn agreed(done: &Value) -> Result<bool, Fail> {
        let done = done.as_object().ok_or_else(|| raised("TypeError"))?;
        Ok(value::truthy(done.get("ok").ok_or_else(|| raised("KeyError"))?))
    }

    /// What a job has read of his could leave in what it searches for, and in which pages it opens. So he is asked, with the
    /// first of it before his eyes, and then it is little. His yes is for what was named to him: when the job has read more
    /// since, he is asked again.
    #[expect(clippy::significant_drop_tightening, reason = "nothing is read into the box while he is asked")]
    async fn may_search(&self, name: &str, given: &Map<String, Value>) -> Result<(), Fail> {
        let mut asking = self.asking.lock().await;
        if asking.permission == Permission::Unlisted {
            return Err(refused("이 일이 보스의 무엇을 읽었는지 다 적지 못해서, 인터넷을 써도 되는지 물을 수 없다. 찾지 않고 끝낸다"));
        }
        let read = self.read()?;
        let new: Vec<String> = read.iter().filter(|one| !asking.shown.contains(one)).cloned().collect();
        if asking.permission != Permission::Denied && !new.is_empty() {
            self.web.little()?;
            self.web.check(name, given)?;
            let (searches, pages) = self.web.left();
            let text = given.get(if name == "search_web" { "query" } else { "url" }).unwrap_or(&Value::Null);
            let more = asking.permission == Permission::Granted;
            let about = json!({"what": name, "text": text, "searches": searches, "pages": pages, "more": more});
            let mut listed = new;
            listed.extend(read.iter().filter(|one| asking.shown.contains(one)).cloned());
            let number = self.propose("web", &about, Some(listed)).await?;
            let agreed = Self::agreed(&self.answered(number).await?)?;
            asking.permission = if agreed { Permission::Granted } else { Permission::Denied };
            asking.shown = read;
        }
        if asking.permission == Permission::Denied {
            return Err(refused("보스의 파일을 읽은 일이라 인터넷을 써도 되는지 물었는데 보스가 허락하지 않았다. 찾지 않고 끝낸다"));
        }
        Ok(())
    }

    /// A phone over adb. He lets this job at it once, unless he has let every job at it; a step that is hard to take back, or
    /// of which the screen does not say what it does, is put to him again, and the gateway does it after his press.
    #[expect(clippy::significant_drop_tightening, reason = "one thing at a time on a phone")]
    async fn phone(&self, given: &Map<String, Value>) -> Result<String, Fail> {
        let mut yes = self.phones.lock().await;
        let phones = &self.acts.phones;
        let Some(device) = given.get("device").filter(|device| value::truthy(device)) else {
            return Ok(phones.devices().await?);
        };
        let device = value::str(device);
        let serial = phone_rules::named(&device)?;
        let step = phone_rules::step(given)?;
        phones.reach(serial).await?; // which phone it is, is told only once it is connected
        if !yes.contains_key(serial) {
            let may = phones.standing(serial).await?
                || Self::agreed(&self.answered(self.propose("phone_use", &json!({"device": serial}), None).await?).await?)?;
            yes.insert(serial.to_owned(), may);
        }
        if yes.get(serial) != Some(&true) {
            return Err(refused("보스가 이 폰을 원격으로 조작해도 된다고 하지 않았다. 하지 않았다"));
        }
        if step == Step::Apps {
            let listed = phones.apps(serial).await?;
            let mut asking = self.asking.lock().await;
            self.has_read(&mut asking, format!("폰의 앱 목록: {serial}"), Held::Names)?;
            return Ok(listed);
        }
        if step != Step::Look {
            if phones.judge(serial, &step).await?.ask {
                let about = json!({"device": serial, "step": serde_json::to_value(&step)?});
                let done = self.answered(self.propose("phone_step", &about, None).await?).await?;
                if !Self::agreed(&done)? {
                    return Err(refused(value::str(done.get("text").ok_or_else(|| raised("KeyError"))?)));
                }
            } else {
                phones.perform(serial, &step).await?;
            }
            tokio::time::sleep(SETTLE).await;
        }
        // a picture of the screen lies in the box before it is listed
        let asking = self.asking.lock().await;
        self.look_at_screen(asking, serial, given.get("picture") == Some(&Value::Bool(true))).await
    }

    async fn look_at_screen(&self, mut asking: MutexGuard<'_, Asking>, serial: &str, picture: bool) -> Result<String, Fail> {
        let seen = self.acts.phones.view(serial, &self.shared.join("phone"), picture).await?;
        self.has_read(&mut asking, format!("폰 화면: {serial}"), Held::Words(seen.clone()))?;
        Ok(seen)
    }

    /// What his observer of the tabs knows of them, one look at his database.
    async fn rex_tab(&self, given: &Map<String, Value>) -> Result<String, Fail> {
        let about = text::strip(&value::said(given, "about")).to_owned();
        let home = self.home.clone();
        let runtime = sys::env_var("XDG_RUNTIME_DIR").map_or_else(|_unset| PathBuf::from("/tmp"), PathBuf::from);
        let looked = sys::blocking(move || {
            let db = home.join(".local/share/velody/context/context.db");
            rex_observer::Observer::new(rex_observer::Places {
                db: db.clone(),
                flow: home.join(".local/state/flow-pane"),
                briefing: home.join(".local/state/velody/briefings"),
                runtime: runtime.join("flow-pane"),
                home,
            })?;
            if about.is_empty() {
                Ok::<_, rex_observer::Failed>(rex_observer::tab_brief(&db, 60)?.join("\n"))
            } else {
                rex_observer::tab_document(&db, &about)
            }
        });
        Ok(looked.await.map_err(|_lost| raised("RuntimeError"))??)
    }

    /// One of the reads of `agent_reach`.
    async fn call(&self, name: &str, given: &Map<String, Value>) -> Result<String, Fail> {
        let his = &self.acts.reach;
        let secret: reach::Screen = |file, name, runtime| velody_store::secrets::has_secret(file, name, runtime);
        Ok(match name {
            "find_files" => his.find_files(&self.home, given).await?,
            "bring" => his.bring(&self.home, given, &self.shared, secret).await?,
            "computer" => his.computer(&self.home, given).await?,
            "git_log" => his.git_log(&self.home, given).await?,
            "rex_tabs" => his.rex_tabs().await?,
            "rex_tab" => self.rex_tab(given).await?,
            "rex_screen" => his.rex_screen(given).await?,
            "mac_look" => his.mac_look(given).await?,
            "mac_bring" => his.mac_bring(given, &self.shared, secret).await?,
            _ => return Err(raised("AttributeError")),
        })
    }

    /// A read of his things, listed as read before it is told: what broke off may have left something in the box.
    async fn look_at(&self, name: &str, given: &Map<String, Value>) -> Result<String, Fail> {
        let mut asking = self.asking.lock().await;
        let (seen, holds, done) = match self.call(name, given).await {
            Ok(said) => match rules::seen(name, given, &said, &self.home, |asked| Ok(velody_out::reach::realpath(asked))) {
                Ok(seen) => {
                    let lists = ["find_files", "computer", "rex_tabs", "mac_look"];
                    let holds = if lists.contains(&name) { Held::Names } else { Held::Words(said.clone()) };
                    // names of files that were left out are names of his files, too
                    match if name == "bring" && said.contains("가져오지 않은 것 ") { self.told_names(given) } else { Ok(None) } {
                        Ok(named) => (named.unwrap_or(seen), holds, Ok(said)),
                        Err(why) => (seen, holds, Err(why)),
                    }
                }
                Err(why) => (String::new(), Held::Names, Err(Fail::from(why))),
            },
            Err(why) => (String::new(), Held::Names, Err(why)),
        };
        self.has_read(&mut asking, seen, holds)?;
        done
    }

    async fn look(&self, name: &str, given: &Map<String, Value>) -> Result<String, Fail> {
        if !self.reach.contains(name) && !(name == "outcome" && self.reach.contains("propose")) {
            return Err(refused("이 일에서는 쓸 수 없다"));
        }
        if TOOLS.iter().any(|(tool, _)| *tool == name) {
            let said = private_read::read(name, given, &self.means, &self.calendars, &self.mails).await?;
            return Ok(text::slice_chars(&said, None, Some(125_000)));
        }
        match name {
            "progress" => {
                let sentence = text::split(&value::said(given, "sentence")).join(" ");
                let part = self.folder.join("doing.part");
                fs::File::create(&part)?.write_all(text::slice_chars(&sentence, None, Some(200)).as_bytes())?;
                sys::rename_file(&part, &self.folder.join("doing"))?;
                Ok("ok".to_owned())
            }
            "propose" => {
                let kind = value::str(given.get("kind").unwrap_or(&Value::Null));
                if ["web", "phone_use", "phone_step"].contains(&kind.as_str()) {
                    return Err(refused(format!("그런 일은 없다: {kind}"))); // the broker asks these itself
                }
                if self.private && !agent_box::PRIVATE_ACTS.contains(&kind.as_str()) && kind != "choose" {
                    return Err(refused("메일이나 일정을 읽는 일에서는 메일과 일정 말고는 바꿀 수 없다"));
                }
                if !self.private && agent_box::SEEN_ACTS.contains(&kind.as_str()) {
                    return Err(refused("그 일은 메일이나 일정을 읽은 일에서만 할 수 있다"));
                }
                Ok(self.propose(&kind, given.get("given").unwrap_or(&Value::Null), None).await?.to_string())
            }
            "outcome" => self.outcome(given).await,
            "phone" => self.phone(given).await,
            "search_web" => {
                self.may_search(name, given).await?;
                Ok(self.web.search(given).await?)
            }
            "open_page" => {
                self.may_search(name, given).await?;
                Ok(self.web.open(given, &self.shared).await?)
            }
            _ => self.look_at(name, given).await,
        }
    }

    async fn outcome(&self, given: &Map<String, Value>) -> Result<String, Fail> {
        let number = match given.get("act").filter(|act| value::truthy(act)) {
            Some(act) => reach::py_int(act)?,
            None => 0,
        };
        let act = self.acts_dir.join(number.to_string());
        if !act.is_dir() {
            return Err(refused("그런 제안이 없다"));
        }
        if !act.join("done.json").exists() {
            return Ok(String::new());
        }
        let done = String::from_utf8(fs::read(act.join("done.json"))?).map_err(|_why| raised("UnicodeDecodeError"))?;
        let about: Value = serde_json::from_slice(&fs::read(act.join("act.json"))?)?;
        let about = about.as_object().ok_or_else(|| raised("TypeError"))?;
        if about.get("kind").ok_or_else(|| raised("KeyError"))? == "command" && Self::agreed(&serde_json::from_str(&done)?)? {
            // what it has printed may be anything of his
            let mut asking = self.asking.lock().await;
            let seen = rules::seen("command", about, &done, &self.home, |asked| Ok(velody_out::reach::realpath(asked)))?;
            self.has_read(&mut asking, seen, Held::Words(done.clone()))?;
        }
        Ok(done)
    }

    /// Answers one `/v/<name>` request.
    async fn request(&self, path: &str, body: &[u8]) -> Option<Reply> {
        let name = path.get(3..).unwrap_or_default();
        let answered = match loaded(body) {
            Ok(Value::Object(given)) => self.look(name, &given).await,
            Ok(_) => self.look(name, &Map::new()).await,
            Err(why) => Err(why),
        };
        match answered {
            Ok(said) => Some(Reply::new(200, &said)),
            Err(Fail::Refused(words)) => Some(Reply::new(403, &words)),
            Err(Fail::Raised(class, said)) if caught(class) => {
                let said = if self.private { "" } else { &said };
                sys::report(format_args!("{}: {class}: {said}", self.named(path)));
                Some(Reply::new(500, &format!("하지 못했다: {class}")))
            }
            // Python prints a traceback, which holds what a private job has read; here the class alone is named
            Err(Fail::Raised(class, _)) => {
                sys::report(format_args!("{}: not answered: {class}", self.named(path)));
                None
            }
        }
    }
}

/// `json.loads(body or b"{}")`
fn loaded(body: &[u8]) -> Result<Value, Fail> {
    if body.is_empty() {
        return Ok(json!({}));
    }
    let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body);
    let said = std::str::from_utf8(body).map_err(|_why| raised("UnicodeDecodeError"))?;
    match serde_json::from_str(said) {
        Ok(value) => Ok(value),
        // `NaN`, a lone surrogate or too deep: refused as no JSON, which Python takes
        Err(why) => Err(why.into()),
    }
}

/// The language model: what of a request may go on goes on, and the answer comes back as it is written.
async fn think(broker: &Broker, body: &[u8], to: &mut http::Writer) -> io::Result<()> {
    let body = match asked(broker, body) {
        Ok(body) => body,
        Err(why) => return to.send(&Reply::new(400, &why)).await,
    };
    let mut headers = Headers::default();
    headers.set("Accept-Encoding", "identity");
    headers.set("Content-Type", "application/json");
    headers.set("Authorization", "Bearer opencodex-loopback");
    let request = PiecesReq {
        url: format!("http://127.0.0.1:{}/v1/chat/completions", broker.proxy).into(),
        method: Method::Post,
        headers,
        body: Some(body),
        timeout_s: 600.0,
        wall_s: None,
        chunk_bytes: 1 << 16,
        max_bytes: None,
        check_length: false,
        pass_status: true,
    };
    let failed = match net::open_streamed(request).await {
        Ok(mut reply) => {
            let kind = Some(reply.content_type()).filter(|kind| !kind.is_empty()).unwrap_or_else(|| "application/json".to_owned());
            to.head(reply.status(), &kind).await?;
            loop {
                match reply.next().await {
                    Ok(Some(piece)) => to.write(&piece).await?,
                    Ok(None) => return Ok(()),
                    // `IncompleteRead` is no `OSError`: the answer is left as it was cut
                    Err(why) if why.body_cut() => return unanswered("IncompleteRead"),
                    Err(why) => break why,
                }
            }
        }
        // what is no HTTP at all, `http.client` does not count as a fault of the line
        Err(OutError::Network(words)) if words == "HTTP exchange failed" => return unanswered("BadStatusLine"),
        Err(why) => why,
    };
    to.send(&Reply::new(502, line_failed(&failed))).await
}

/// Ends a request whose failure Python does not catch.
#[expect(clippy::unnecessary_wraps, reason = "what `think` returns at such an end")]
fn unanswered(class: &str) -> io::Result<()> {
    sys::report(format_args!("not answered: {class}"));
    Ok(())
}

/// The body that goes on to the model; what it says when it is something else.
fn asked(broker: &Broker, body: &[u8]) -> Result<Vec<u8>, String> {
    let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body);
    let said = std::str::from_utf8(body).map_err(|_why| velody_logic::py::os::not_utf8(body))?;
    if let Some(why) = velody_logic::py::json::loads_error(said) {
        return Err(why);
    }
    let asked: Value = serde_json::from_str(said).map_err(|why| why.to_string())?;
    let Value::Object(asked) = asked else {
        return Err(format!("'{}' object has no attribute 'get'", agent_box::kind_of(&asked)));
    };
    agent_box::model_request(&asked, &broker.models).map_err(|why| why.to_string())
}

/// One connection, one request.
async fn handle(broker: Arc<Broker>, stream: UnixStream) {
    let (reading, mut writing) = http::split(stream);
    let answered = async {
        let mut reading = reading;
        let head = reading.head().await?;
        let (post, length) = match head {
            Head::Closed => return Ok(()),
            Head::Refused(reply) => return writing.send(&reply).await,
            Head::Post(post, length) => (post, length),
        };
        writing.set(post.headers_out);
        // `int(headers.get("Content-Length") or 0)`: what is no number ends the request with no answer
        let size = match length.filter(|length| !length.is_empty()) {
            Some(length) => match velody_logic::py::num::int_of(&length) {
                Ok(size) => size,
                Err(_) => {
                    sys::report(format_args!("not answered: ValueError"));
                    return Ok(());
                }
            },
            None => 0,
        };
        // below nothing would be read without end
        if size < 0 {
            return writing.send(&Reply::new(404, "no such way")).await;
        }
        if post.path == "/v1/chat/completions" && size < 64 << 20 {
            let body = reading.body(size).await?;
            return think(&broker, &body, &mut writing).await;
        }
        if !post.path.starts_with("/v/") || size > 4 << 20 {
            return writing.send(&Reply::new(404, "no such way")).await;
        }
        let body = reading.body(size).await?;
        match broker.request(&post.path, &body).await {
            Some(reply) => writing.send(&reply).await.inspect_err(|why| {
                // Python's handler takes it for a failure of the request itself, and fails again saying so
                if why.kind() == io::ErrorKind::BrokenPipe && reply.ok() {
                    let said = if broker.private { "" } else { "[Errno 32] Broken pipe" };
                    sys::report(format_args!("{}: BrokenPipeError: {said}", broker.named(&post.path)));
                }
            }),
            None => Ok(()),
        }
    };
    if let Err(why) = answered.await {
        if why.kind() == io::ErrorKind::BrokenPipe {
            sys::report(format_args!("not answered: BrokenPipeError"));
        } else {
            sys::report(format_args!("agent-box: a request was not answered to its end: {}", why.kind()));
        }
    }
    writing.close().await;
}

/// `os.path.normpath` of a path from the root: `.` and `..` taken as words, and two slashes at its start kept.
fn normal(path: &Path) -> PathBuf {
    let written = path.as_os_str().as_encoded_bytes();
    let start = if written.starts_with(b"//") && !written.starts_with(b"///") { "//" } else { "/" };
    let mut out = PathBuf::from(start);
    for part in path.components() {
        match part {
            Component::Normal(part) => out.push(part),
            Component::ParentDir => {
                out.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
        }
    }
    out
}

/// A file of the Mac that was still coming when an earlier box was killed has not been looked through: it goes.
fn drop_unscreened(work: &Path) {
    let Ok(found) = fs::read_dir(work) else { return };
    for entry in found.filter_map(Result::ok) {
        if entry.file_name().as_encoded_bytes().starts_with(b"mac-")
            && entry.file_type().is_ok_and(|kind| !kind.is_dir())
            && let Err(why) = fs::remove_file(entry.path())
        {
            sys::report(format_args!("agent-box: a file that was not looked through stays: {}", why.kind()));
        }
    }
}

/// Every connection of the box, each on its own.
pub(super) async fn serve(broker: Arc<Broker>, listener: UnixListener) {
    let mut handlers = JoinSet::new();
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                handlers.spawn(handle(Arc::clone(&broker), stream));
            }
            // the socket is gone
            Err(why) if why.kind() == io::ErrorKind::InvalidInput => return,
            Err(why) => {
                sys::report(format_args!("agent-box: no connection: {}", why.kind()));
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        while handlers.try_join_next().is_some() {}
    }
}
