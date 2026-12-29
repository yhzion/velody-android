//! His agent at work (`agent_jobs.py`, G21). Every order is a run of omp of its own in a box of its own, so a short
//! question never waits behind a long job, and nothing a run does reaches anything of his.
//!
//! A run is a service of the user's systemd: it goes on when the gateway restarts, and what comes of it waits in its
//! folder until he has been told. The folder is out of reach of the run:
//!
//! ```text
//! job.json              the order and how it ended
//! spec.json system.md   what the box is made from      out.txt err.txt exit   what the run has left
//! doing                 what it is at, in one sentence of its own
//! acts/<n>/             what it wants done outside, frozen (agent_acts): act.json and files; spent, once it is
//!                       being done; done.json, what came of it
//! ```
//!
//! A job that reads his mail or calendar (`private`) has no work folder and no conversation on a disk; its prompt and
//! its answer are kept in memory and go when he has been told, when it is stopped, and after an hour in any case.
//!
//! The Python holds one lock over the table while it starts, looks at, stops or writes a job, and runs its slow calls
//! in threads that no cancel ends. So does this: [`Jobs::lock`] and [`thread`].

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::fs::{DirBuilder, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use velody_logic::agent_jobs::{AT_ONCE, Other, may_launch};
use velody_logic::means::{self, MEANS};
use velody_logic::py::date::strftime_system;
use velody_logic::py::num::json_dumps;
use velody_logic::py::os::newlines;
use velody_logic::py::re::{Flags, Re, ReError};
use velody_logic::py::text;
use velody_logic::py::value::truthy;
use velody_logic::{mac, sys};
use velody_out::run::{CollectSpec, CommandSpec, Decode, OutError, OutputData, collect};
use velody_serve::{Cancel, Stop, Turn, Turnstile};
use velody_store::means::Settings;

use crate::gateway::Core;
use crate::passed::{JobHow, JobRef};
use crate::promise::Promise;
use crate::shared::{DECLINED, NO_PRESS};
use crate::spawn::{self, Tasks};

/// `logging.getLogger("velody.agent")`
const LOG: &str = "velody.agent";
/// A run that takes longer hangs.
const LONGEST_S: u32 = 4 * 3600;
/// So long he can come back to a job,
const KEPT_S: f64 = 48.0 * 3600.0;
/// and so long the mind has it in view.
const RECENT_S: f64 = 6.0 * 3600.0;
const ALIVE_EVERY_S: f64 = 5.0;
/// Others wait while systemd is asked, so it is not given long.
const SYSTEMCTL_S: u64 = 5;
const SYSTEMD_RUN_S: u64 = 20;
/// What of the gateway's surroundings a run is given.
const GIVEN: [&str; 10] = [
    "PATH",
    "SSH_AUTH_SOCK",
    "VELODY_MAC",
    "VELODY_MODEL_PORT",
    "VELODY_CLAUDE",
    "VELODY_COMPANY_STATE",
    "VELODY_GOOGLE_STATE",
    "VELODY_GMAIL_STATE",
    "VELODY_MICROSOFT",
    "VELODY_MEANS_FILE",
];

/// One job of his agent.
#[derive(Debug)]
pub struct Job {
    pub id: String,
    pub order: String,
    pub device: String,
    /// He has ordered something for a tab,
    pub tabs: bool,
    /// and has pressed the button for this very order.
    pub agreed: bool,
    pub at: f64,
    /// `working`, `done`, `failed`, `stopped`.
    pub state: String,
    pub ended: f64,
    pub told: bool,
    /// Part of an answer, and no job of its own.
    pub chore: bool,
    /// It reads his mail or calendar.
    pub private: bool,
    /// It runs; before that it waits until nothing runs that it must not run beside.
    pub launched: bool,
    pub result: String,
    /// The folder of its files and its conversation, which a later job may go on with.
    pub work: String,
    /// The number of an act -> what came of it: kept with the job, for the folder of a private one goes when it ends.
    pub came: Map<String, Value>,
    /// Where the documents it has placed for him are; none of those of a job that reads his mail or calendar.
    pub files: Vec<Value>,
    pub places: IndexMap<String, String>,
    /// The numbers of what waits to be done.
    pub acts: Vec<Value>,
    /// The question that waits for his button.
    pub waits: String,
    pub looked: f64,
    /// It is known that nothing of it runs any more.
    pub gone: bool,
}

impl Job {
    fn new(id: String, order: String) -> Self {
        Self {
            id,
            order,
            device: String::new(),
            tabs: false,
            agreed: false,
            at: 0.0,
            state: "working".to_owned(),
            ended: 0.0,
            told: false,
            chore: false,
            private: false,
            launched: false,
            result: String::new(),
            work: String::new(),
            came: Map::new(),
            files: Vec::new(),
            places: IndexMap::new(),
            acts: Vec::new(),
            waits: String::new(),
            looked: 0.0,
            gone: false,
        }
    }

    /// Whether it is to run and has not begun: it waits for its turn.
    fn waiting(&self) -> bool {
        self.state == "working" && !self.launched
    }

    /// `job.json`: the fields of the Python in its order, without what only the running gateway knows.
    fn kept(&self) -> Value {
        let places: Map<String, Value> = self.places.iter().map(|(to, what)| (to.clone(), Value::from(what.as_str()))).collect();
        let fields = [
            ("id", Value::from(self.id.as_str())),
            ("order", Value::from(self.order.as_str())),
            ("device", Value::from(self.device.as_str())),
            ("tabs", Value::from(self.tabs)),
            ("agreed", Value::from(self.agreed)),
            ("at", Value::from(self.at)),
            ("state", Value::from(self.state.as_str())),
            ("ended", Value::from(self.ended)),
            ("told", Value::from(self.told)),
            ("chore", Value::from(self.chore)),
            ("private", Value::from(self.private)),
            ("launched", Value::from(self.launched)),
            ("result", Value::from(if self.private { "" } else { self.result.as_str() })),
            ("work", Value::from(self.work.as_str())),
            ("came", Value::Object(self.came.clone())),
            ("files", Value::Array(self.files.clone())),
            ("places", Value::Object(places)),
        ];
        Value::Object(fields.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
    }

    /// `Job(**json.loads(…))`. Python takes a value of any kind; one that no program of Velody has written is refused
    /// here as what cannot be read.
    fn from_kept(written: &[u8]) -> Result<Self, &'static str> {
        let Ok(Value::Object(fields)) = serde_json::from_slice(written) else { return Err("not an object of JSON") };
        if !fields.contains_key("id") || !fields.contains_key("order") {
            return Err("no id or order");
        }
        let text = |value: Value| if let Value::String(text) = value { Ok(text) } else { Err("not a word") };
        let flag = |value: &Value| value.as_bool().ok_or("not yes or no");
        let number = |value: &Value| value.as_f64().ok_or("not a number");
        let mut job = Self::new(String::new(), String::new());
        for (key, value) in fields {
            match key.as_str() {
                "id" => job.id = text(value)?,
                "order" => job.order = text(value)?,
                "device" => job.device = text(value)?,
                "tabs" => job.tabs = flag(&value)?,
                "agreed" => job.agreed = flag(&value)?,
                "at" => job.at = number(&value)?,
                "state" => job.state = text(value)?,
                "ended" => job.ended = number(&value)?,
                "told" => job.told = flag(&value)?,
                "chore" => job.chore = flag(&value)?,
                "private" => job.private = flag(&value)?,
                "launched" => job.launched = flag(&value)?,
                "result" => job.result = text(value)?,
                "work" => job.work = text(value)?,
                "came" => job.came = if let Value::Object(came) = value { came } else { return Err("not what came") },
                "files" => job.files = if let Value::Array(files) = value { files } else { return Err("not files") },
                "places" => {
                    let Value::Object(places) = value else { return Err("not places") };
                    job.places = places.into_iter().map(|(to, what)| text(what).map(|what| (to, what))).collect::<Result<_, _>>()?;
                }
                "acts" => job.acts = if let Value::Array(acts) = value { acts } else { return Err("not acts") },
                "waits" => job.waits = text(value)?,
                "looked" => job.looked = number(&value)?,
                "gone" => job.gone = flag(&value)?,
                _ => return Err("a field that a job has not"),
            }
        }
        Ok(job)
    }
}

/// The jobs, in the order they were made.
#[derive(Debug)]
pub struct Jobs {
    pub jobs: IndexMap<String, JobRef>,
    /// Boxes that run and that nobody knows any more; `None`: it has not been possible to look for them.
    pub strays: Option<IndexMap<String, JobRef>>,
    /// `_lock`: held while a job is started, looked at, stopped or written.
    pub lock: Turnstile,
    /// `asyncio.to_thread`: work that goes on when whoever asked for it is cancelled.
    threads: Tasks,
}

impl Default for Jobs {
    fn default() -> Self {
        Self { jobs: IndexMap::new(), strays: None, lock: Turnstile::default(), threads: Tasks::new(&Cancel::new()) }
    }
}

/// The jobs of before a restart that he has not been told about. What nobody comes back to any more is removed.
///
/// Which boxes run that nobody knows is asked of systemd right after: this takes its turn for that here, so nothing is
/// started or looked at before it is known. Only on the loop.
#[must_use]
pub fn load(core: &Rc<Core>) -> Vec<JobRef> {
    let turn = core.jobs.borrow().lock.enter();
    let folder = core.config.agent_state.join("jobs");
    let mut names: Vec<OsString> =
        std::fs::read_dir(&folder).map(|found| found.flatten().map(|one| one.file_name()).collect()).unwrap_or_default();
    names.sort_unstable();
    let mut chores = Vec::new();
    for name in names {
        let path = folder.join(&name).join("job.json");
        if !path.exists() {
            continue;
        }
        let read = std::fs::read(&path).map_err(|why| why.kind().to_string()).and_then(|bytes| Ok(Job::from_kept(&bytes)?));
        let mut job = match read {
            Ok(job) => job,
            Err(why) => {
                tracing::warn!(target: LOG, "job {} cannot be read: {why}", name.to_string_lossy());
                continue;
            }
        };
        if job.chore {
            // the answer that waited for it is gone
            chores.push(job);
            continue;
        }
        if job.state != "working" && core.clock.wall() - job.ended > KEPT_S {
            left_of(core, &job).iter().for_each(|path| remove_tree(path));
            continue;
        }
        if job.private && !job.told && job.state == "done" {
            if let Ok(out) = read_replacing(&memory(core, &job.id).join("out.txt")) {
                text::strip(&out).clone_into(&mut job.result);
            }
            job.state = if job.result.is_empty() { "failed" } else { "done" }.to_owned();
        }
        core.jobs.borrow_mut().jobs.entry(job.id.clone()).or_insert_with(|| Rc::new(RefCell::new(job)));
    }
    let at = Rc::clone(core);
    core.jobs.borrow().threads.spawn("boxes nobody knows looked for", move |_| async move {
        let _turn = turn.await;
        find_strays(&at).await?;
        // else they are still to be recognised by their folders
        if at.jobs.borrow().strays.is_some() {
            for job in &chores {
                cleared(left_of(&at, job)).await;
            }
        }
        Ok(())
    });
    let table = core.jobs.borrow();
    table
        .jobs
        .values()
        .filter(|job| {
            let job = job.borrow();
            !job.told && !job.chore
        })
        .cloned()
        .collect()
}

/// Whether no more jobs can be taken on.
#[must_use]
pub fn full(core: &Rc<Core>) -> bool {
    let table = core.jobs.borrow();
    let at_work = table.jobs.values().filter(|job| {
        let job = job.borrow();
        job.state == "working" && !job.chore
    });
    at_work.count() >= AT_ONCE
}

/// What he may still ask about, the latest last.
#[must_use]
pub fn recent(core: &Rc<Core>) -> Vec<JobRef> {
    let now = core.clock.wall();
    let table = core.jobs.borrow();
    table
        .jobs
        .values()
        .filter(|job| {
            let job = job.borrow();
            !job.chore && (job.state == "working" || now - job.ended < RECENT_S)
        })
        .cloned()
        .collect()
}

/// Starts a job; `prompt` is what its box is given.
///
/// # Errors
/// When it cannot be started.
pub async fn start(core: &Rc<Core>, order: &str, prompt: &str, how: JobHow) -> Result<JobRef, Stop> {
    let (at, order, prompt) = (Rc::clone(core), order.to_owned(), prompt.to_owned());
    thread(core, "a job started", async move { started(&at, order, &prompt, how).await }).await
}

/// What is said of the documents of a job that could not place them.
#[must_use]
pub fn placement_problem(job: &JobRef) -> String {
    let job = job.borrow();
    velody_logic::agent_jobs::placement_problem(job.places.values(), !job.files.is_empty()).to_owned()
}

/// Brings `job` up to date: whether it has ended, and what it wants to have done.
///
/// # Errors
/// When it cannot be looked at.
pub async fn look(core: &Rc<Core>, job: &JobRef) -> Result<(), Stop> {
    let (at, job) = (Rc::clone(core), Rc::clone(job));
    thread(core, "a job looked at", async move {
        let _turn = turn(&at).await;
        looked(&at, &job).await
    })
    .await
}

/// What the job says it is doing now.
#[must_use]
pub fn doing(core: &Rc<Core>, job: &JobRef) -> String {
    let at = folder(core, &job.borrow().id).join("doing");
    std::fs::read_to_string(at).map(|said| text::strip(&newlines(said)).to_owned()).unwrap_or_default()
}

/// The act `number` of a job, and the folder it lies in.
///
/// # Errors
/// When it cannot be read.
pub async fn act(core: &Rc<Core>, job: &JobRef, number: i64) -> Result<(Map<String, Value>, PathBuf), Stop> {
    let folder = acts_dir(core, &job.borrow()).join(number.to_string());
    thread(core, "an act read", async move { Ok((asked_of(&folder)?, folder)) }).await
}

/// The kinds of what it wants to have done, while it is at it and after it is over: what goes on with a change to his
/// mail or calendar has to be a job that reads them.
#[must_use]
pub fn wanted(core: &Rc<Core>, job: &JobRef) -> Vec<String> {
    let mut found: Vec<(i64, PathBuf)> = proposals(&acts_dir(core, &job.borrow()))
        .into_iter()
        .filter_map(|folder| number_of(&folder).map(|number| (number, folder)))
        .collect();
    found.sort_unstable_by_key(|&(number, _)| number);
    found.iter().filter_map(|(_, folder)| Some(asked_of(folder).ok()?.get("kind")?.as_str()?.to_owned())).collect()
}

/// What of his it has read, or a job it goes on with (`Job.read`).
#[must_use]
pub fn read(_core: &Rc<Core>, job: &JobRef) -> Vec<String> {
    read_of(&job.borrow())
}

/// Whether an act may be done now. It is said once, for good: what broke off in the middle is not done a second time.
///
/// # Errors
/// When that cannot be written down.
pub async fn spend(core: &Rc<Core>, job: &JobRef, number: i64) -> Result<bool, Stop> {
    let (at, job) = (Rc::clone(core), Rc::clone(job));
    thread(core, "an act spent", async move {
        let spent = acts_dir(&at, &job.borrow()).join(number.to_string()).join("spent");
        match touch_new(&spent) {
            // spent already, or gone with the job that had it in memory
            Err(why) if matches!(why.kind(), io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound) => return Ok(false),
            done => done?,
        }
        let _turn = turn(&at).await;
        // until it is settled nobody knows
        gone_is_fine(came(&at, &job, number, "unsure", false))?;
        Ok(true)
    })
    .await
}

/// An act that waits, for his button or to be begun, is not done: what is said of the job counts it.
///
/// # Errors
/// When that cannot be written down.
pub async fn taken_up(core: &Rc<Core>, job: &JobRef, number: i64) -> Result<(), Stop> {
    let (at, job) = (Rc::clone(core), Rc::clone(job));
    thread(core, "an act taken up", async move {
        let _turn = turn(&at).await;
        let known = job.borrow().came.contains_key(&number.to_string());
        if !known {
            came(&at, &job, number, "not done", false)?;
        }
        Ok(())
    })
    .await
}

/// Whether this is the first time that `what` is done for this job; it is remembered through a restart.
///
/// # Errors
/// When that cannot be written down.
pub async fn once(core: &Rc<Core>, job: &JobRef, what: &str) -> Result<bool, Stop> {
    let hash = mac::sha256_hex(what.as_bytes());
    let name = format!("once-{}", hash.get(..32).unwrap_or(&hash));
    match touch_new(&folder(core, &job.borrow().id).join(name)) {
        Ok(()) => Ok(true),
        Err(why) if why.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(why) => Err(why.into()),
    }
}

/// What came of an act, for the run that waits for it. `note`: "partly", "not done" or "unsure", where `good` does not
/// tell it.
///
/// # Errors
/// When it cannot be written down.
pub async fn settle(core: &Rc<Core>, job: &JobRef, number: i64, good: bool, text: &str, note: &str) -> Result<(), Stop> {
    let outcome = match note {
        "" if good => "done",
        "" => "not done",
        note => note,
    };
    let declined = !good && (text == DECLINED || text == NO_PRESS);
    let done = json_dumps(&json!({"ok": good, "text": text}), false, false, false);
    let (at, job, outcome) = (Rc::clone(core), Rc::clone(job), outcome.to_owned());
    thread(core, "an act settled", async move {
        {
            let _turn = turn(&at).await;
            // the folder of a private job that has ended
            gone_is_fine(came(&at, &job, number, &outcome, declined))?;
        }
        let answer = acts_dir(&at, &job.borrow()).join(number.to_string()).join("done.json");
        // the job was removed meanwhile
        gone_is_fine(write_private(&answer, &done))?;
        Ok(())
    })
    .await
}

/// Stops a job; false when it had ended.
///
/// # Errors
/// When it cannot be stopped.
pub async fn stop(core: &Rc<Core>, job: &JobRef) -> Result<bool, Stop> {
    let (at, job) = (Rc::clone(core), Rc::clone(job));
    thread(core, "a job stopped", async move { stopped(&at, &job).await }).await
}

/// He has heard about it. The answer of a private one is not kept any longer.
///
/// # Errors
/// When that cannot be written down.
pub async fn told(core: &Rc<Core>, job: &JobRef) -> Result<(), Stop> {
    let (at, job) = (Rc::clone(core), Rc::clone(job));
    thread(core, "a job told", async move {
        // an act that ends meanwhile saves the job too
        let _turn = turn(&at).await;
        let kept = {
            let mut job = job.borrow_mut();
            job.told = true;
            memory(&at, &job.id)
        };
        cleared(vec![kept]).await;
        Ok(save(&at, &job.borrow())?)
    })
    .await
}

/// A short piece of work an answer waits for: whether it was done, and what it answered. It runs to its end, or to
/// `limit` seconds, also when who asked has left.
///
/// # Errors
/// When it cannot be started.
pub async fn ask(core: &Rc<Core>, prompt: &str, limit: f64) -> Result<(bool, String), Stop> {
    let (at, prompt) = (Rc::clone(core), prompt.to_owned());
    thread(core, "a chore of the agent", async move {
        let job = started(&at, String::new(), &prompt, JobHow { chore: true, ..JobHow::default() }).await?;
        let until = at.clock.mono() + limit;
        loop {
            {
                let _turn = turn(&at).await;
                looked(&at, &job).await?;
            }
            if job.borrow().state != "working" || at.clock.mono() >= until {
                break;
            }
            at.clock.sleep(0.4).await;
        }
        stopped(&at, &job).await?;
        let _turn = turn(&at).await;
        let (left, came) = {
            let job = job.borrow();
            at.jobs.borrow_mut().jobs.shift_remove(&job.id);
            (left_of(&at, &job), (job.state == "done", job.result.clone()))
        };
        cleared(left).await;
        Ok(came)
    })
    .await
}

/// `asyncio.to_thread`: `work` goes on to its end when the one who asked for it is cancelled, and that one hears the
/// cancel at once.
async fn thread<T: 'static>(core: &Core, name: &'static str, work: impl Future<Output = Result<T, Stop>> + 'static) -> Result<T, Stop> {
    let done = Rc::new(Promise::<Cell<Option<Result<T, Stop>>>>::default());
    let said = Rc::clone(&done);
    core.jobs.borrow().threads.spawn(name, move |_| async move {
        said.set(Cell::new(Some(work.await)));
        Ok(())
    });
    let never = Cancel::new();
    let result = spawn::wait(done.wait(&never)).await??;
    result.take().unwrap_or(Err(Stop::Cancelled))
}

async fn turn(core: &Core) -> Turn {
    let place = core.jobs.borrow().lock.enter();
    place.await
}

/// `subprocess.run(argv, stdin=DEVNULL, capture_output=True, text=True, timeout=…)`: whether it ended well and what it
/// wrote; `None`: it could not be started or did not end in time (`OSError`, `SubprocessError`).
async fn run(argv: Vec<OsString>, timeout_s: u64, label: &'static str) -> Result<Option<(bool, String)>, Stop> {
    let spec = CollectSpec {
        command: CommandSpec { argv, program_label: Some(label), ..CommandSpec::default() },
        decode: Decode::Utf8Strict,
        timeout: Some(Duration::from_secs(timeout_s)),
        ..CollectSpec::default()
    };
    match collect(&spec).await {
        Ok(done) => {
            let out = if let Some(OutputData::Text(out)) = done.stdout { out } else { String::new() };
            Ok(Some((done.exit.ok(), out)))
        }
        // `UnicodeDecodeError` is none of the two
        Err(why) if matches!(why.kind(), OutError::Decode) => Err(why.into()),
        Err(_) => Ok(None),
    }
}

/// What systemd says; `None` when it gives no answer.
async fn systemctl(args: &[&str]) -> Result<Option<String>, Stop> {
    let argv = ["systemctl", "--user"].iter().chain(args).map(OsString::from).collect();
    Ok(run(argv, SYSTEMCTL_S, "systemctl").await?.and_then(|(ok, out)| {
        let said = text::strip(&out);
        (ok || !said.is_empty()).then(|| said.to_owned())
    }))
}

/// Whether systemd says that nothing of the unit runs. No answer is no yes.
async fn inactive(unit: &str) -> Result<bool, Stop> {
    Ok(matches!(systemctl(&["is-active", unit]).await?.as_deref(), Some("inactive" | "failed" | "unknown")))
}

fn unit(id: &str) -> String {
    format!("velody-job-{id}")
}

fn folder(core: &Core, id: &str) -> PathBuf {
    core.config.agent_state.join("jobs").join(id)
}

fn memory(core: &Core, id: &str) -> PathBuf {
    core.config.agent_run.join(id)
}

/// Where its proposals lie: those of a job that reads his mail or calendar hold what stands there, and are kept in
/// memory.
fn acts_dir(core: &Core, job: &Job) -> PathBuf {
    let mut at = if job.private { memory(core, &job.id) } else { folder(core, &job.id) };
    at.push("acts");
    at
}

/// Whether its box may still be there, also when the job is over for him.
async fn runs(core: &Core, job: &JobRef) -> Result<bool, Stop> {
    let ask = {
        let job = job.borrow();
        (job.launched && !job.gone && job.state != "working").then(|| job.id.clone())
    };
    if let Some(id) = ask {
        // Whether it is known that its box has ended.
        let gone = folder(core, &id).join("exit").exists() || inactive(&unit(&id)).await?;
        job.borrow_mut().gone = gone;
    }
    let job = job.borrow();
    Ok(job.launched && !job.gone)
}

/// Boxes of before a restart whose job cannot be read, or is not to be kept, are ended; until that is known no other
/// starts. The lock is held.
async fn find_strays(core: &Core) -> Result<(), Stop> {
    static UNIT: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"velody-job-([\w-]+)\.service", Flags::EMPTY));
    let Some(units) = systemctl(&["list-units", "--all", "--plain", "--no-legend", "velody-job-*"]).await? else { return Ok(()) };
    core.jobs.borrow_mut().strays = Some(IndexMap::new());
    for found in UNIT.as_ref().map_err(Clone::clone)?.finditer(&units)? {
        let Some(number) = found.group(1) else { continue };
        // those of another gateway have their folder elsewhere
        if core.jobs.borrow().jobs.contains_key(number) || !folder(core, number).is_dir() {
            continue;
        }
        let mut stray = Job::new(number.to_owned(), String::new());
        stray.state = "failed".to_owned();
        stray.launched = true;
        if let Some(strays) = &mut core.jobs.borrow_mut().strays {
            strays.insert(number.to_owned(), Rc::new(RefCell::new(stray)));
        }
        tracing::warn!(target: LOG, "job {number} runs and nobody knows it: it is stopped");
        systemctl(&["stop", "--no-block", &unit(number)]).await?;
    }
    Ok(())
}

/// Starts the box of `job` if nothing runs that it must not run beside (`velody_logic::agent_jobs::may_launch`). The
/// lock is held.
async fn launch_when_free(core: &Core, job: &JobRef) -> Result<(), Stop> {
    if job.borrow().launched {
        return Ok(());
    }
    if core.jobs.borrow().strays.is_none() {
        find_strays(core).await?;
    }
    let (strays, known) = {
        let table = core.jobs.borrow();
        let Some(strays) = &table.strays else { return Ok(()) };
        let known: Vec<JobRef> = table.jobs.values().filter(|other| !Rc::ptr_eq(other, job)).cloned().collect();
        (strays.values().cloned().collect::<Vec<_>>(), known)
    };
    // systemd is asked of one box after the other, and of no further one once the answer is no
    let mut stray = false;
    for other in &strays {
        if runs(core, other).await? {
            stray = true;
            break;
        }
    }
    let (private, at) = {
        let job = job.borrow();
        (job.private, job.at)
    };
    let mut held = stray;
    let mut others = Vec::with_capacity(known.len());
    for other in &known {
        let asked = !held && (private || other.borrow().private);
        let up = asked && runs(core, other).await?;
        held |= up;
        let other = other.borrow();
        others.push(Other { private: other.private, runs: up, waiting: other.waiting(), at: other.at });
    }
    if !may_launch(private, at, stray, &others, core.clock.wall()) {
        return Ok(());
    }
    job.borrow_mut().launched = true;
    save(core, &job.borrow())?;
    let id = job.borrow().id.clone();
    if !launch(core, &id).await? {
        tracing::warn!(target: LOG, "job {id} did not start");
        // it may have, and only the answer was late
        systemctl(&["stop", "--no-block", &unit(&id)]).await?;
        end(core, job, "failed", String::new()).await?;
    }
    Ok(())
}

/// Starts the run; whether systemd has taken it.
async fn launch(core: &Core, id: &str) -> Result<bool, Stop> {
    // Pin the worker to this gateway even if a different release is staged while a job waits.
    let worker = std::env::current_exe()?.with_file_name("velody-work");
    if !worker.symlink_metadata().is_ok_and(|file| file.is_file() && file.len() > 0 && file.permissions().mode() & 0o111 != 0) {
        return Ok(false);
    }
    let here = std::fs::canonicalize(&core.config.backend).unwrap_or_else(|_| core.config.backend.clone());
    let mut argv: Vec<OsString> = ["systemd-run", "--user", "--collect", "--quiet", "--unit"].into_iter().map(OsString::from).collect();
    argv.push(unit(id).into());
    argv.push("--working-directory".into());
    argv.push(here.into());
    let longest = format!("RuntimeMaxSec={LONGEST_S}");
    for limit in [longest.as_str(), "UMask=0077", "MemoryMax=12G", "MemorySwapMax=0", "TasksMax=1024", "LimitFSIZE=8G", "CPUWeight=30"] {
        argv.push("-p".into());
        argv.push(limit.into());
    }
    // in the order of the surroundings, as `os.environ` gives them
    for (key, value) in std::env::vars_os() {
        if key.to_str().is_some_and(|key| GIVEN.contains(&key)) {
            let mut given = OsString::from("--setenv=");
            given.push(key);
            given.push("=");
            given.push(value);
            argv.push(given);
        }
    }
    argv.push(worker.into());
    argv.push("agent-box".into());
    argv.push(folder(core, id).into());
    Ok(run(argv, SYSTEMD_RUN_S, "systemd-run").await?.is_some_and(|(ok, _)| ok))
}

/// `start`, in its thread.
async fn started(core: &Core, order: String, prompt: &str, how: JobHow) -> Result<JobRef, Stop> {
    let JobHow { device, tabs, agreed, private, read, chore, after } = how;
    let now = core.clock.wall();
    let id = format!("{}-{}", strftime_system("%m%d-%H%M%S", now)?, core.ids.hex(4)?);
    let mut job = Job { device, tabs, agreed, at: now, chore, private, ..Job::new(id, order) };
    let earlier = after.and_then(|after| {
        let after = after.borrow();
        let goes_on = after.state != "working" && !private && !after.work.is_empty() && Path::new(&after.work).is_dir();
        goes_on.then(|| after.work.clone())
    });
    let goes_on = earlier.is_some();
    if !private {
        job.work = match earlier {
            Some(work) => work,
            None => utf8(&core.config.agent_state.join("work").join(&job.id))?.to_owned(),
        };
    }
    let (kept, held) = (folder(core, &job.id), memory(core, &job.id));
    make_folder(&kept, false)?;
    make_folder(&held, false)?;
    if read && read_of(&job).is_empty() {
        // Of a private job `work` is empty, and Python writes `read` into the folder the gateway runs in.
        let work = Path::new(&job.work);
        make_folder(if job.work.is_empty() { Path::new(".") } else { work }, true)?;
        write_private(&work.join("read"), "앞서 한 일의 결과\n")?;
    }
    let allowed = if private { allowed(core)? } else { Vec::new() };
    let prompts = if private { "agent_private_prompt.md" } else { "agent_system_prompt.md" };
    let system = newlines(std::fs::read_to_string(core.config.backend.join(prompts))?);
    write_private(&kept.join("system.md"), &system.replace("{means}", &means::for_agent()))?;
    let omp = std::fs::canonicalize(&core.config.omp).unwrap_or_else(|_| core.config.omp.clone());
    let spec = json!({
        "order": job.order,
        "private": private,
        "chore": chore,
        "means": allowed,
        "models": core.models.pool("agent")?,
        "thinking": core.config.agent_thinking,
        "omp": utf8(&omp)?,
        "work": job.work,
        "memory": utf8(&held)?,
    });
    write_private(&kept.join("spec.json"), &json_dumps(&spec, false, false, false))?;
    write_private(&held.join("prompt.txt"), prompt)?;
    save(core, &job)?;
    let job = Rc::new(RefCell::new(job));
    let _turn = turn(core).await;
    let id = job.borrow().id.clone();
    core.jobs.borrow_mut().jobs.insert(id.clone(), Rc::clone(&job));
    launch_when_free(core, &job).await?;
    let began = if job.borrow().launched { "started" } else { "waits for its turn" };
    tracing::info!(target: LOG, "job {id} {began}{}", if goes_on { " (goes on)" } else { "" });
    Ok(job)
}

/// The names of what of his a private job may read.
fn allowed(core: &Core) -> Result<Vec<&'static str>, Stop> {
    let settings = Settings { path: &core.config.means_file };
    let mut allowed: Vec<&'static str> =
        MEANS.iter().filter(|means| !means.allows.is_empty() && settings.allowed(means)).map(|means| means.name).collect();
    allowed.extend(core.accounts.company.consents(|scope| settings.reads_company(scope.name()))?);
    Ok(allowed)
}

/// `_end`. The job is as the arguments say also when it cannot be written down.
async fn end(core: &Core, job: &JobRef, state: &str, result: String) -> io::Result<()> {
    let problem = if matches!(state, "done" | "failed") { placement_problem(job) } else { String::new() };
    let (state, result) = if problem.is_empty() { (state, result) } else { ("failed", problem) };
    {
        let mut job = job.borrow_mut();
        state.clone_into(&mut job.state);
        job.result = result;
        job.ended = core.clock.wall();
        job.acts.clear();
        job.waits.clear();
    }
    save(core, &job.borrow())?;
    let kept = {
        let job = job.borrow();
        (!job.private || state != "done").then(|| memory(core, &job.id))
    };
    cleared(kept.into_iter().collect()).await;
    let job = job.borrow();
    let took = job.ended - job.at;
    tracing::info!(target: LOG, "job {} {state} after {took:.0}s{}", job.id, if job.private { " (private)" } else { "" });
    Ok(())
}

/// `look`, with the lock held.
async fn looked(core: &Core, job: &JobRef) -> Result<(), Stop> {
    let (working, launched, id, private) = {
        let job = job.borrow();
        (job.state == "working", job.launched, job.id.clone(), job.private)
    };
    if !working {
        return Ok(());
    }
    if !launched {
        return launch_when_free(core, job).await;
    }
    let mut alive = true;
    // before `exit` is read: it may end in between
    if core.clock.mono() - job.borrow().looked > ALIVE_EVERY_S {
        job.borrow_mut().looked = core.clock.mono();
        // no answer is no end
        alive = !inactive(&unit(&id)).await?;
    }
    let kept = folder(core, &id);
    if let Ok(code) = std::fs::read(kept.join("exit")) {
        let code = String::from_utf8(code)?;
        let code = text::strip(&code);
        let out = if private { memory(core, &id) } else { kept.clone() };
        let result = read_replacing(&out.join("out.txt")).map(|out| text::strip(&out).to_owned()).unwrap_or_default();
        let done = code == "0" && !result.is_empty();
        if !done {
            let said =
                if private || !read_of(&job.borrow()).is_empty() { Some(String::new()) } else { end_of(&kept.join("err.txt"), 300).ok() };
            if let Some(tail) = said {
                tracing::warn!(target: LOG, "job {id} ended with {code}: {tail}");
            }
        }
        // What cannot be written down here is met again below.
        if end(core, job, if done { "done" } else { "failed" }, result).await.is_ok() {
            return Ok(());
        }
    }
    if !alive {
        return Ok(end(core, job, "failed", String::new()).await?);
    }
    let mut waiting = Vec::new();
    for proposal in proposals(&acts_dir(core, &job.borrow())) {
        if !proposal.join("done.json").exists() {
            waiting.push(number_of(&proposal).ok_or_else(|| shape("a proposal without a number"))?);
        }
    }
    waiting.sort_unstable();
    job.borrow_mut().acts = waiting.into_iter().map(Value::from).collect();
    Ok(())
}

/// `stop`, in its thread.
async fn stopped(core: &Core, job: &JobRef) -> Result<bool, Stop> {
    let _turn = turn(core).await;
    looked(core, job).await?;
    if job.borrow().state != "working" {
        return Ok(false);
    }
    let unit = unit(&job.borrow().id);
    systemctl(&["stop", &unit]).await?;
    end(core, job, "stopped", String::new()).await?;
    job.borrow_mut().told = true;
    save(core, &job.borrow())?;
    Ok(true)
}

/// `_came`: keeps what came of an act with the job. A leave to search or to use a phone and a choice of his change
/// nothing outside and are not kept. The lock is held.
fn came(core: &Core, job: &JobRef, number: i64, outcome: &str, declined: bool) -> io::Result<()> {
    let key = number.to_string();
    let folder = acts_dir(core, &job.borrow()).join(&key);
    let asked = match asked_of(&folder) {
        Err(why) if why.kind() == io::ErrorKind::NotFound && job.borrow().came.contains_key(&key) => Map::new(),
        asked => asked?,
    };
    let kind = asked.get("kind").and_then(Value::as_str);
    if matches!(kind, Some("web" | "phone_use" | "choose")) {
        return Ok(());
    }
    {
        let mut job = job.borrow_mut();
        if kind == Some("place") || job.private && job.places.contains_key(&key) {
            let status = if declined { "declined" } else { outcome };
            if job.private {
                job.places.insert(key.clone(), status.to_owned());
            } else {
                for file in asked.get("files").and_then(Value::as_array).ok_or_else(|| shape("no files"))? {
                    let path = file.get("to").ok_or_else(|| shape("a file without a place"))?;
                    let receipt = file.get("sha").filter(|sha| truthy(sha)).unwrap_or(path);
                    let receipt = receipt.as_str().ok_or_else(|| shape("a place that is no word"))?;
                    job.places.insert(receipt.to_owned(), status.to_owned());
                    if outcome == "done" && !job.files.contains(path) {
                        job.files.push(path.clone());
                    }
                }
            }
        }
        job.came.insert(key, outcome.into());
    }
    save(core, &job.borrow())
}

/// `with contextlib.suppress(FileNotFoundError)`
fn gone_is_fine(done: io::Result<()>) -> io::Result<()> {
    match done {
        Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

fn shape(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

/// `act.json` of the proposal in `folder`.
fn asked_of(folder: &Path) -> io::Result<Map<String, Value>> {
    let written = std::fs::read(folder.join("act.json"))?;
    serde_json::from_slice(&written).map_err(|_wrong| shape("act.json is not an object of JSON"))
}

/// `glob("*/act.json")`: the folders of proposals that are whole.
fn proposals(acts: &Path) -> Vec<PathBuf> {
    let Ok(found) = std::fs::read_dir(acts) else { return Vec::new() };
    found.flatten().map(|one| one.path()).filter(|folder| folder.join("act.json").exists()).collect()
}

fn number_of(folder: &Path) -> Option<i64> {
    folder.file_name()?.to_str()?.parse().ok()
}

fn read_of(job: &Job) -> Vec<String> {
    if job.work.is_empty() {
        return Vec::new();
    }
    // Its last name may end in half a letter, on a disk that was full. Python raises over that at every look; to take the list for
    // empty would open what the job has read to all.
    read_replacing(&Path::new(&job.work).join("read")).map(|read| text::splitlines(&read)).unwrap_or_default()
}

/// `read_text(errors="replace")`
fn read_replacing(path: &Path) -> io::Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(newlines(String::from_utf8(bytes).unwrap_or_else(|wrong| String::from_utf8_lossy(wrong.as_bytes()).into_owned())))
}

/// The end of a file that the box can write to, however long it has made it: at most `most` characters of it.
fn end_of(path: &Path, most: u64) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    // a character is four bytes at most
    let read = most.saturating_mul(4);
    file.seek(SeekFrom::Start(file.metadata()?.len().saturating_sub(read)))?;
    let mut bytes = Vec::new();
    file.take(read).read_to_end(&mut bytes)?;
    let said = String::from_utf8_lossy(&bytes);
    let skipped = said.chars().count().saturating_sub(usize::try_from(most).unwrap_or(usize::MAX));
    Ok(said.chars().skip(skipped).collect())
}

/// `_write`: whoever reads finds the old file or the new one, and nobody but him may read it. No folder is made: what
/// was removed stays removed. It does not wait for the disk, as Python does not: this runs on the loop that sends her voice.
#[expect(clippy::disallowed_methods, reason = "a rename that is not to wait for the disk; the other one is sys::rename_file")]
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".part");
    let part = path.with_file_name(name);
    let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&part)?;
    file.write_all(text.as_bytes())?;
    // also one that was there already
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&part, path)
}

fn save(core: &Core, job: &Job) -> io::Result<()> {
    write_private(&folder(core, &job.id).join("job.json"), &json_dumps(&job.kept(), false, false, false))
}

/// `touch(exist_ok=False)`
fn touch_new(path: &Path) -> io::Result<()> {
    OpenOptions::new().write(true).create_new(true).open(path).map(drop)
}

/// `mkdir(mode=0o700, parents=True, exist_ok=…)`: the last folder is his alone, those on the way are as any other.
fn make_folder(path: &Path, exist_ok: bool) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    match DirBuilder::new().mode(0o700).create(path) {
        Err(why) if exist_ok && why.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        done => done,
    }
}

fn utf8(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| shape("a path that is no text"))
}

/// What `_remove` takes away of a job.
fn left_of(core: &Core, job: &Job) -> Vec<PathBuf> {
    let mut left = vec![folder(core, &job.id), memory(core, &job.id)];
    let shared = core.jobs.borrow().jobs.values().any(|other| {
        let other = other.borrow();
        other.work == job.work && other.id != job.id
    });
    if !job.work.is_empty() && !shared {
        left.push(PathBuf::from(&job.work));
    }
    left
}

/// Takes these folders away beside the loop: one may hold thousands of files.
async fn cleared(folders: Vec<PathBuf>) {
    if !folders.is_empty() && sys::blocking(move || folders.iter().for_each(|folder| remove_tree(folder))).await.is_err() {
        tracing::error!(target: LOG, "the folders of a job were not cleared away");
    }
}

/// `shutil.rmtree(path, ignore_errors=True)`: all that can go goes; a link is left alone.
fn remove_tree(path: &Path) {
    if !path.symlink_metadata().is_ok_and(|at| at.is_dir()) || std::fs::remove_dir_all(path).is_ok() {
        return;
    }
    // it stopped at the first thing that would not go, which a box may have made
    let mut folders = vec![path.to_path_buf()];
    let mut next = 0_usize;
    while let Some(folder) = folders.get(next).cloned() {
        next = next.saturating_add(1);
        let Ok(found) = std::fs::read_dir(&folder) else { continue };
        for one in found.flatten() {
            if one.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(one.path());
            } else {
                drop(std::fs::remove_file(one.path()));
            }
        }
    }
    for folder in folders.iter().rev() {
        drop(std::fs::remove_dir(folder));
    }
}
