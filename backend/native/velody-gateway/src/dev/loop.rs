//! G23, the development loop: start, tabs, implementer (`dev_loop.py`). `merge` (G24) is the rest of `DevLoop`, `delivery`
//! (G25) what `dev_delivery.py` adds to it.
//!
//! The Python runs every method of the loop in a thread of its own (`asyncio.to_thread`), which no cancel ends. Nothing here
//! hears one either: await them bare. A caller that must leave at once starts the call in `Tasks` of its own.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use velody_logic::dev_loop::{self as rules, PullRequest, Task as Brief, Turn};
use velody_logic::model_choice;
use velody_logic::py::{os, text, value};
use velody_logic::sys;
use velody_out::run::{NotRun, TextRun};
use velody_out::temp;
use velody_serve::{Stop, Turnstile};

use crate::config::Config;
use crate::gateway::Core;
use crate::shared::{REVIEW_FILES, UNDECIDED};

const DEFAULT_REPO: &str = "yhzion/velody-android";
const DEFAULT_CHECKOUT: &str = "/home/feel_so_good/yhzion/velody-android";
const DEFAULT_WT_ROOT: &str = "/home/feel_so_good/yhzion/velody-wt";
/// Under the home folder.
const DEFAULT_STATE_DIR: &str = ".local/state/velody/dev";
/// "closed": he sent it back, or its pull request was settled outside this loop.
const TERMINAL_STAGES: [&str; 3] = ["released", "failed", "closed"];
const REX_S: u64 = 30;

/// A change of the app, from the wish to its release. The fields stand in the Python's order, which its files keep.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct DevTask {
    pub id: String,
    pub request: String,
    pub repo: String,
    pub issue_number: Option<i64>,
    pub branch: String,
    pub worktree: String,
    pub stage: String,
    pub pr_number: Option<i64>,
    pub pr_url: String,
    pub summary: String,
    pub test_result: String,
    pub version: String,
    pub error: String,
    pub updated_ts: f64,
    pub title: String,
    /// What he has added since the running turn began.
    pub waiting: Vec<String>,
    /// What the running turn was given of it: it waits again when that turn comes to nothing.
    pub given: Vec<String>,
    /// All that he has added since his first words.
    pub said: Vec<String>,
    /// The commit that is under review, or was last.
    pub reviewed: String,
    /// Faults that the reviewers have named and its implementer has not been given yet.
    pub found: Vec<String>,
    /// Those that the running turn was given: they wait again when it comes to nothing.
    pub handed: Vec<String>,
    /// Its implementer has been given the faults of a review: he is asked next, without another review.
    pub mended: bool,
    /// Faults that its implementer has not mended, and why.
    pub left: Vec<String>,
    /// It has not said which it has mended.
    pub unaccounted: bool,
    /// Nobody could review it, and the question to him says so.
    pub unchecked: bool,
    /// The task this one waits for, when both change the same thing.
    pub after: String,
    /// Other tasks that want the same: closed when this one is applied.
    pub twins: Vec<String>,
    /// Those of its twins that the question he said yes to has named, each as it was then (``coordinator.proposal``).
    #[serde(serialize_with = "written_closes", deserialize_with = "read_closes")]
    pub closes: IndexMap<String, Vec<Value>>,
    /// The main commit its pull request was last repaired against.
    pub repaired_on: String,
    pub repairs: u32,
    /// Turns begun after the first.
    pub round: u32,
    /// Immutable proposal he was asked about, including any mending.
    pub approval_head: String,
    /// Only pr_refresh can advance the approved branch without another decision.
    pub refreshed_head: String,
    /// Every commit that pr_refresh has made of it: GitHub may show an earlier one for a moment.
    pub heads: Vec<String>,
    pub approved_at: f64,
    /// GitHub was asked to merge it, and has neither refused nor been seen to have done it.
    pub merge_requested: bool,
    /// GitHub has shown it merged. Nothing that it shows later takes that back.
    pub merge_seen: bool,
    /// Since when it waits to hear what has come of the merge.
    pub merge_since: f64,
    pub merge_attempts: u32,
    pub merge_error: String,
    /// PR mergeCommit, not the (possibly newer) tip of main.
    pub merged_sha: String,
    /// Verified remote tag; version may later name a different app that includes this change.
    pub tag: String,
    pub tag_pushes: u32,
    pub publish_failures: u32,
    pub app_sha: String,
    pub released_at: f64,
    pub rollout: String,
    pub roll_started: bool,
    pub roll_evidence: Map<String, Value>,
    pub trial: String,
    pub pin_latest: bool,
    pub trial_evidence: String,
    pub cleanup: String,
    pub cleanup_reason: String,
    pub bundle: String,
    pub issue_closed: bool,
    pub worktree_removed: bool,
    /// Only a disposable directory made by this task, never the implementation tree.
    pub review_folder: String,
}

impl Default for DevTask {
    /// The defaults of the Python's dataclass.
    fn default() -> Self {
        Self {
            id: String::new(),
            request: String::new(),
            repo: DEFAULT_REPO.to_owned(),
            issue_number: None,
            branch: String::new(),
            worktree: String::new(),
            stage: "planned".to_owned(),
            pr_number: None,
            pr_url: String::new(),
            summary: String::new(),
            test_result: String::new(),
            version: String::new(),
            error: String::new(),
            updated_ts: 0.0,
            title: String::new(),
            waiting: Vec::new(),
            given: Vec::new(),
            said: Vec::new(),
            reviewed: String::new(),
            found: Vec::new(),
            handed: Vec::new(),
            mended: false,
            left: Vec::new(),
            unaccounted: false,
            unchecked: false,
            after: String::new(),
            twins: Vec::new(),
            closes: IndexMap::new(),
            repaired_on: String::new(),
            repairs: 0,
            round: 0,
            approval_head: String::new(),
            refreshed_head: String::new(),
            heads: Vec::new(),
            approved_at: 0.0,
            merge_requested: false,
            merge_seen: false,
            merge_since: 0.0,
            merge_attempts: 0,
            merge_error: String::new(),
            merged_sha: String::new(),
            tag: String::new(),
            tag_pushes: 0,
            publish_failures: 0,
            app_sha: String::new(),
            released_at: 0.0,
            rollout: String::new(),
            roll_started: false,
            roll_evidence: Map::new(),
            trial: "none".to_owned(),
            pin_latest: false,
            trial_evidence: String::new(),
            cleanup: "pending".to_owned(),
            cleanup_reason: String::new(),
            bundle: String::new(),
            issue_closed: false,
            worktree_removed: false,
            review_folder: String::new(),
        }
    }
}

fn written_closes<S: Serializer>(closes: &IndexMap<String, Vec<Value>>, out: S) -> Result<S::Ok, S::Error> {
    out.collect_map(closes)
}

fn read_closes<'de, D: Deserializer<'de>>(from: D) -> Result<IndexMap<String, Vec<Value>>, D::Error> {
    Map::deserialize(from)?
        .into_iter()
        .map(|(id, shown)| Vec::deserialize(shown).map(|shown| (id, shown)).map_err(serde::de::Error::custom))
        .collect()
}

impl DevTask {
    /// It may have been merged. Until that is known nobody builds on it, sends it back or offers it again.
    #[must_use]
    pub fn unsure(&self) -> bool {
        (self.merge_requested || self.merge_seen) && self.merged_sha.is_empty()
    }

    /// The task as a file of the loop keeps it; `None` for one that Python's `_load_file` passes over.
    fn read(saved: &[u8]) -> Result<Option<Self>, Stop> {
        let Ok(saved) = std::str::from_utf8(saved) else { return Ok(None) };
        let Ok(mut data) = serde_json::from_str::<Value>(saved) else { return Ok(None) };
        let Some(fields) = data.as_object_mut() else { return Err(raised("a task file holds no object")) };
        if fields.get("stage").and_then(Value::as_str) == Some("released") && !fields.contains_key("cleanup") {
            fields.insert("cleanup".to_owned(), "not-recorded".into()); // never initiate cleanup for a historical release
        }
        if !fields.get("closes").is_some_and(Value::is_object) {
            fields.insert("closes".to_owned(), Value::Object(Map::new())); // from before 1.2.56: they stay his to decide
        }
        if !fields.contains_key("id") || !fields.contains_key("request") {
            return Err(raised("a task file has no id or no request"));
        }
        Self::deserialize(data).map(Some).map_err(|wrong| raised(format!("a task file holds what no task has: {wrong}")))
    }
}

/// What the Python raises here, in its words.
#[derive(Debug)]
pub(crate) struct Fault {
    pub words: String,
    /// An `OSError` or a `ValueError`: what `approve` and `release_status` catch.
    pub caught: bool,
}

impl fmt::Display for Fault {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.words)
    }
}

impl std::error::Error for Fault {}

fn raised(words: impl Into<String>) -> Stop {
    Stop::from(Fault { words: words.into(), caught: false })
}

/// An `OSError` or `ValueError`.
pub(crate) fn failed(words: impl Into<String>) -> Stop {
    Stop::from(Fault { words: words.into(), caught: true })
}

/// The words of an error that `except (OSError, ValueError)` takes; else the error again.
pub(crate) fn caught(stop: Stop) -> Result<String, Stop> {
    match stop {
        Stop::Failed(why) => match why.downcast::<Fault>() {
            Ok(fault) if fault.caught => Ok(fault.words),
            Ok(fault) => Err(Stop::Failed(fault)),
            Err(why) => Err(Stop::Failed(why)),
        },
        Stop::Cancelled => Err(Stop::Cancelled),
    }
}

/// An `OSError` of a file.
pub(crate) fn file_fault(path: &Path) -> impl FnOnce(io::Error) -> Stop {
    move |wrong| failed(os::error(&wrong, path))
}

/// `path.read_text(encoding="utf-8")`
pub(crate) fn read_text(path: &Path) -> Result<String, Stop> {
    let bytes = fs::read(path).map_err(file_fault(path))?;
    String::from_utf8(bytes).map(os::newlines).map_err(|wrong| failed(os::not_utf8(wrong.as_bytes())))
}

/// `json.loads(path.read_text())`; its errors are those of an `OSError` or a `ValueError`.
pub(crate) fn read_json(path: &Path) -> Result<Value, Stop> {
    let said = read_text(path)?;
    serde_json::from_str(&said).map_err(|wrong| failed(velody_logic::py::json::loads_error(&said).unwrap_or_else(|| wrong.to_string())))
}

fn write_text(path: &Path, content: &str) -> io::Result<()> {
    fs::File::create(path)
        .and_then(|mut file| file.write_all(content.as_bytes()))
        .map_err(|wrong| io::Error::other(os::error(&wrong, path)))
}

/// Where the loop works (`DevLoop.__init__`'s arguments).
#[derive(Debug)]
pub struct Places {
    pub state_dir: PathBuf,
    pub checkout: PathBuf,
    pub wt_root: PathBuf,
    pub repo: String,
    /// How long GitHub may say nothing about the checks.
    pub ci_timeout: f64,
    pub ci_poll_interval: f64,
}

impl Places {
    #[must_use]
    pub fn of(config: &Config) -> Self {
        Self {
            state_dir: config.home.join(DEFAULT_STATE_DIR),
            checkout: DEFAULT_CHECKOUT.into(),
            wt_root: DEFAULT_WT_ROOT.into(),
            repo: DEFAULT_REPO.to_owned(),
            ci_timeout: 600.0,
            ci_poll_interval: 10.0,
        }
    }
}

/// The loop. The ledger in `state_dir` is the one list of this work.
pub struct DevLoop {
    pub(crate) core: Rc<Core>,
    pub(crate) places: Places,
    /// The watcher, his new words and his buttons change the same tasks. Who changes one reads it again under this lock first;
    /// a task in the stage "applying" belongs to `approve` alone, which takes minutes and does not hold the lock meanwhile.
    pub(crate) lock: Turnstile,
}

impl fmt::Debug for DevLoop {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("DevLoop").field("places", &self.places).finish_non_exhaustive()
    }
}

/// A list of tabs or of their processes, as Rex names them.
pub type Listed = Vec<Map<String, Value>>;

/// Where git reads what a worktree of `worktree` shall not commit; `None` when `worktree` is no checkout.
fn exclude_path(worktree: &Path) -> io::Result<Option<PathBuf>> {
    let dotgit = worktree.join(".git");
    if dotgit.is_dir() {
        return Ok(Some(dotgit.join("info/exclude")));
    }
    if !dotgit.is_file() {
        return Ok(None);
    }
    let raw = fs::read(&dotgit).map_err(|wrong| io::Error::other(os::error(&wrong, &dotgit)))?;
    let raw = os::newlines(String::from_utf8_lossy(&raw).into_owned());
    let Some(gitdir) = text::strip(&raw).strip_prefix("gitdir:") else { return Ok(None) };
    let mut gitdir = PathBuf::from(text::strip(gitdir));
    if gitdir.is_relative() {
        gitdir = resolved(&worktree.join(gitdir));
    }
    let commondir = gitdir.join("commondir");
    let common = if commondir.is_file() {
        let bytes = fs::read(&commondir).map_err(|wrong| io::Error::other(os::error(&wrong, &commondir)))?;
        let said = String::from_utf8(bytes).map_err(|wrong| io::Error::new(io::ErrorKind::InvalidData, os::not_utf8(wrong.as_bytes())))?;
        let rel = PathBuf::from(text::strip(&said));
        if rel.is_absolute() { rel } else { resolved(&gitdir.join(rel)) }
    } else {
        gitdir
    };
    Ok(Some(common.join("info/exclude")))
}

/// `Path.resolve()`, also of what is not there.
pub(crate) fn resolved(path: &Path) -> PathBuf {
    if let Ok(real) = path.canonicalize() {
        return real;
    }
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                out.push(part);
                if let Ok(real) = out.canonicalize() {
                    out = real;
                }
            }
        }
    }
    out
}

/// `shutil.copyfile`: the content alone.
fn copy_content(from: &Path, to: &Path) -> io::Result<()> {
    let wrong = |path: &Path, error: io::Error| io::Error::other(os::error(&error, path));
    let mut source = fs::File::open(from).map_err(|error| wrong(from, error))?;
    let mut target = fs::File::create(to).map_err(|error| wrong(to, error))?;
    io::copy(&mut source, &mut target).map(drop).map_err(|error| wrong(to, error))
}

fn make_parent(path: &Path) -> io::Result<()> {
    path.parent().map_or(Ok(()), |parent| fs::create_dir_all(parent).map_err(|wrong| io::Error::other(os::error(&wrong, parent))))
}

/// Gradle reads the SDK location from `local.properties`, which is ignored by git: without it in the fresh worktree the
/// implementer cannot build at all.
pub(crate) fn copy_sdk_path(checkout: &Path, worktree: &Path) -> io::Result<()> {
    let source = checkout.join("local.properties");
    if !source.is_file() {
        return Ok(());
    }
    let target = worktree.join("local.properties");
    make_parent(&target)?;
    copy_content(&source, &target)
}

fn copy_published(checkout: &Path, worktree: &Path) -> io::Result<()> {
    // As `glob`: what cannot be listed holds nothing.
    let Ok(sources) = fs::read_dir(checkout.join("backend/.native")) else { return Ok(()) };
    for source in sources.flatten() {
        let module = source.path().join("velody_native.abi3.so");
        if module.symlink_metadata().is_err() {
            continue;
        }
        let target = worktree.join("backend/.native").join(source.file_name()).join("velody_native.abi3.so");
        if target.exists() {
            continue;
        }
        make_parent(&target)?;
        let parent = target.parent().unwrap_or(worktree);
        let folder = temp::folder(parent, "tmp").map_err(|wrong| io::Error::other(os::error(&wrong, parent)))?;
        let part = folder.join("velody_native.abi3.so");
        let made = copy_content(&module, &part).and_then(|()| match fs::hard_link(&part, &target) {
            Err(wrong) if wrong.kind() != io::ErrorKind::AlreadyExists => Err(io::Error::other(os::error(&wrong, &target))),
            _ => Ok(()),
        });
        fs::remove_dir_all(&folder).map_err(|wrong| io::Error::other(os::error(&wrong, &folder)))?;
        made?;
    }
    Ok(())
}

/// Carries published modules, not build output or partial files; the loader chooses the source ID it needs.
///
/// # Errors
/// When a file cannot be copied; its words are Python's.
pub async fn copy_native(checkout: &Path, worktree: &Path) -> io::Result<()> {
    let (checkout, worktree) = (checkout.to_owned(), worktree.to_owned());
    sys::blocking(move || copy_published(&checkout, &worktree)).await.map_err(|wrong| io::Error::other(wrong.to_string()))?
}

/// `value.get(key)` is true.
fn has(process: &Map<String, Value>, key: &str) -> bool {
    process.get(key).is_some_and(value::truthy)
}

/// A task as its briefs read it.
fn brief(task: &DevTask) -> Brief {
    Brief {
        request: task.request.clone(),
        repo: task.repo.clone(),
        issue_number: task.issue_number,
        branch: task.branch.clone(),
        worktree: task.worktree.clone(),
        pr_number: task.pr_number,
        waiting: task.waiting.clone(),
        found: task.found.clone(),
        mended: task.mended,
    }
}

/// What the rules of a turn change, taken out of the task and put back.
pub(crate) fn in_turn(task: &mut DevTask, change: impl FnOnce(&mut Turn)) {
    let mut turn = Turn {
        waiting: std::mem::take(&mut task.waiting),
        given: std::mem::take(&mut task.given),
        found: std::mem::take(&mut task.found),
        handed: std::mem::take(&mut task.handed),
        left: std::mem::take(&mut task.left),
        unaccounted: task.unaccounted,
    };
    change(&mut turn);
    task.waiting = turn.waiting;
    task.given = turn.given;
    task.found = turn.found;
    task.handed = turn.handed;
    task.left = turn.left;
    task.unaccounted = turn.unaccounted;
}

impl DevLoop {
    /// # Errors
    /// When its folder cannot be made.
    pub fn new(core: &Rc<Core>) -> io::Result<Rc<Self>> {
        Self::at(core, Places::of(&core.config))
    }

    /// The loop in `places`.
    ///
    /// # Errors
    /// When its folder cannot be made.
    pub fn at(core: &Rc<Core>, places: Places) -> io::Result<Rc<Self>> {
        fs::create_dir_all(&places.state_dir)?;
        fs::set_permissions(&places.state_dir, fs::Permissions::from_mode(0o700))?;
        Ok(Rc::new(Self { core: Rc::clone(core), places, lock: Turnstile::default() }))
    }

    pub(crate) fn now(&self) -> f64 {
        self.core.clock.wall()
    }

    /// `_subprocess_runner`: a program that does not start or end in time answers with a code of its own.
    ///
    /// # Errors
    /// When it writes what is no text.
    pub(crate) async fn run(&self, argv: &[&str], cwd: Option<&Path>, timeout_s: u64) -> Result<(i64, String, String), Stop> {
        let label = match argv.first().copied() {
            Some("git") => "git",
            Some("gh") => "gh",
            Some("rex") => "rex",
            Some("lsof") => "lsof",
            Some("systemd-run") => "systemd-run",
            _ => "child program",
        };
        match velody_out::run::text(TextRun { argv, cwd, env: &[], input: None, timeout_s, label }).await {
            Ok(ran) => Ok((ran.code, ran.out, ran.err)),
            Err(NotRun::Timeout(_)) => Ok((124, String::new(), format!("timeout after {timeout_s}s"))),
            Err(NotRun::Os(words)) => Ok((127, String::new(), words)),
            Err(NotRun::NotText(words)) => Err(failed(words)),
        }
    }

    /// A command of the loop's own, in its checkout.
    pub(crate) async fn there(&self, argv: &[&str], timeout_s: u64) -> Result<(i64, String, String), Stop> {
        self.run(argv, Some(&self.places.checkout), timeout_s).await
    }

    /// `git -C checkout …`, run in the checkout.
    pub(crate) async fn git(&self, args: &[&str], timeout_s: u64) -> Result<(i64, String, String), Stop> {
        let checkout = self.places.checkout.to_string_lossy();
        let argv: Vec<&str> = ["git", "-C", &checkout].into_iter().chain(args.iter().copied()).collect();
        self.there(&argv, timeout_s).await
    }

    /// `_default_rex`
    pub(crate) async fn rex(&self, argv: &[&str]) -> Result<(i64, String, String), Stop> {
        self.run(argv, None, REX_S).await
    }

    fn task_path(&self, task_id: &str) -> PathBuf {
        self.places.state_dir.join(format!("{task_id}.json"))
    }

    fn load_file(&self, path: &Path) -> Result<Option<DevTask>, Stop> {
        match fs::read(path) {
            Ok(saved) => DevTask::read(&saved),
            Err(_) => Ok(None),
        }
    }

    /// # Errors
    /// When the file holds what Python's `_load_file` raises over.
    #[expect(clippy::unused_async, reason = "the frame declares it async")]
    pub async fn load(&self, task_id: &str) -> Result<Option<DevTask>, Stop> {
        self.load_file(&self.task_path(task_id))
    }

    /// Writes a task down; `news`: it is stamped as changed now (`_save`).
    ///
    /// # Errors
    /// When it cannot be written.
    #[expect(clippy::unused_async, reason = "the frame declares it async")]
    pub async fn save(&self, task: &mut DevTask, news: bool) -> Result<(), Stop> {
        if news {
            task.updated_ts = self.now();
        }
        let written = serde_json::to_string_pretty(task)?;
        let path = self.task_path(&task.id);
        sys::replace_file_unsynced(&path, 0o600, written.as_bytes()).map_err(file_fault(&path))
    }

    /// The tasks, the last changed first.
    ///
    /// # Errors
    /// When one cannot be read.
    #[expect(clippy::unused_async, reason = "the frame declares it async")]
    pub async fn all(&self) -> Result<Vec<DevTask>, Stop> {
        let folder = &self.places.state_dir;
        let mut paths = Vec::new();
        for entry in fs::read_dir(folder).map_err(file_fault(folder))? {
            let path = entry.map_err(file_fault(folder))?.path();
            if path.file_name().is_some_and(|name| name.as_encoded_bytes().ends_with(b".json")) {
                paths.push(path);
            }
        }
        paths.sort();
        let mut tasks = Vec::with_capacity(paths.len());
        for path in paths {
            tasks.extend(self.load_file(&path)?);
        }
        tasks.sort_by(|a, b| b.updated_ts.total_cmp(&a.updated_ts));
        Ok(tasks)
    }

    /// Those the watcher still has to follow.
    ///
    /// # Errors
    /// When they cannot be read.
    pub async fn active(&self) -> Result<Vec<DevTask>, Stop> {
        let mut tasks = self.all().await?;
        tasks.retain(|task| !TERMINAL_STAGES.contains(&task.stage.as_str()) && task.stage != "asked");
        Ok(tasks)
    }

    fn fresh(&self, request: &str) -> Result<DevTask, Stop> {
        let id = velody_serve::Ids::hex(&self.core.ids, 12)?;
        Ok(DevTask { id, request: request.to_owned(), repo: self.places.repo.clone(), ..DevTask::default() })
    }

    /// A wish that may belong to the task `task_id` stays on record until he says where it goes.
    ///
    /// # Errors
    /// When it cannot be written.
    pub async fn ask(&self, request: &str, task_id: &str) -> Result<DevTask, Stop> {
        let mut task = self.fresh(request)?;
        task.stage = "asked".to_owned();
        task.after = task_id.to_owned();
        self.save(&mut task, true).await?;
        Ok(task)
    }

    /// The question `task_id`, answered: it leaves the list. `None` when it has been answered before.
    ///
    /// # Errors
    /// When it cannot be read or taken away.
    pub async fn take(&self, task_id: &str) -> Result<Option<DevTask>, Stop> {
        let _held = self.lock.enter().await;
        let Some(task) = self.load(task_id).await?.filter(|task| task.stage == "asked") else { return Ok(None) };
        let path = self.task_path(&task.id);
        fs::remove_file(&path).map_err(file_fault(&path))?;
        Ok(Some(task))
    }

    /// The task has come to nothing, for `message` (`_fail`).
    ///
    /// # Errors
    /// When it cannot be written.
    pub async fn fail(&self, task: &mut DevTask, message: &str) -> Result<(), Stop> {
        task.stage = "failed".to_owned();
        task.error = text::slice_chars(message, None, Some(400));
        in_turn(task, rules::came_to_nothing);
        self.save(task, true).await
    }

    /// `return self._fail(task, message)`
    pub(crate) async fn failed_with(&self, mut task: DevTask, message: &str) -> Result<DevTask, Stop> {
        self.fail(&mut task, message).await?;
        Ok(task)
    }

    /// Keeps the task's own files out of its commits (`_exclude`).
    ///
    /// # Errors
    /// When the worktree has no such file (`InvalidData`: it holds what is no text, which `_begin` does not catch).
    #[expect(clippy::unused_async, reason = "the frame declares it async")]
    pub async fn exclude(&self, task: &DevTask) -> io::Result<()> {
        let Some(exclude) = exclude_path(Path::new(&task.worktree))? else {
            return Err(io::Error::other(format!("cannot find git exclude for worktree {}", task.worktree)));
        };
        make_parent(&exclude)?;
        let existing = if exclude.is_file() {
            let bytes = fs::read(&exclude).map_err(|wrong| io::Error::other(os::error(&wrong, &exclude)))?;
            String::from_utf8(bytes).map_err(|wrong| io::Error::new(io::ErrorKind::InvalidData, os::not_utf8(wrong.as_bytes())))?
        } else {
            String::new()
        };
        let mut lines = text::splitlines(&os::newlines(existing));
        let had = lines.len();
        for entry in [".velody-brief.md", ".velody-followup.md", ".velody-result.json"].into_iter().chain(REVIEW_FILES) {
            if !lines.iter().any(|line| line == entry) {
                lines.push(entry.to_owned());
            }
        }
        if lines.len() > had {
            write_text(&exclude, &(lines.join("\n") + "\n"))?;
        }
        Ok(())
    }

    /// The error of a file of the worktree: `_begin` and `resume` catch an `OSError`, and nothing else.
    async fn briefless(&self, task: DevTask, wrong: io::Error) -> Result<DevTask, Stop> {
        if wrong.kind() == io::ErrorKind::InvalidData {
            return Err(failed(wrong.to_string()));
        }
        self.failed_with(task, &format!("작업 브리프를 쓰지 못했어요: {wrong}")).await
    }

    /// # Errors
    /// What writing the task or reading the choice of models raises.
    pub async fn start(&self, request: &str, title: Option<&str>, after: &str) -> Result<DevTask, Stop> {
        let title = text::strip(title.filter(|title| !title.is_empty()).unwrap_or(request));
        let mut task = self.fresh(request)?;
        self.save(&mut task, true).await?;
        let body = format!("보스가 벨로디에게 음성으로 요청했어요.\n\n> {request}\n\n벨로디 개발 루프가 자동으로 연 이슈입니다.");
        let argv = ["gh", "issue", "create", "-R", &self.places.repo, "--title", title, "--body", &body, "--label", "enhancement"];
        let (code, out, err) = self.there(&argv, 60).await?;
        if code != 0 {
            let why = format!("이슈를 만들지 못했어요: {}", rules::detail(code, &out, &err));
            return self.failed_with(task, &why).await;
        }
        let Some(number) = rules::issue_in(&out).map_err(|wrong| raised(format!("{wrong:?}")))?.and_then(|n| i64::try_from(n).ok()) else {
            let said = if out.is_empty() { &err } else { &out };
            let why = format!("이슈 번호를 읽지 못했어요: {}", text::slice_chars(text::strip(said), None, Some(160)));
            return self.failed_with(task, &why).await;
        };
        task.issue_number = Some(number);
        task.stage = "issue_opened".to_owned();
        task.title = title.to_owned();
        task.after = after.to_owned();
        self.save(&mut task, true).await?;
        if self.held(&task).await? {
            task.stage = "queued".to_owned(); // it starts when the other has left the implementer's hands
            self.save(&mut task, true).await?;
            return Ok(task);
        }
        self.begin(task).await
    }

    /// Whether it waits for another task (`_held`).
    ///
    /// # Errors
    /// When that task cannot be read.
    pub async fn held(&self, task: &DevTask) -> Result<bool, Stop> {
        if task.after.is_empty() {
            return Ok(false);
        }
        let other = self.load(&task.after).await?;
        Ok(other.is_some_and(|other| !TERMINAL_STAGES.contains(&other.stage.as_str()) || other.unsure()))
    }

    /// Makes its worktree and launches its implementer (`_begin`).
    ///
    /// # Errors
    /// What the files of the worktree raise.
    pub async fn begin(&self, mut task: DevTask) -> Result<DevTask, Stop> {
        let (code, out, err) = self.git(&["fetch", "origin", "main"], 120).await?;
        if code != 0 {
            let why = format!("저장소를 최신 상태로 가져오지 못했어요: {}", rules::detail(code, &out, &err));
            return self.failed_with(task, &why).await;
        }
        let number = rules::issue(task.issue_number);
        task.branch = format!("velody-dev/{number}-{}", rules::slug(&task.title));
        let worktree = self.places.wt_root.join(format!("dev-{number}"));
        task.worktree = worktree.to_string_lossy().into_owned();
        fs::create_dir_all(&self.places.wt_root).map_err(file_fault(&self.places.wt_root))?;
        let argv = ["worktree", "add", "-b", &task.branch, &task.worktree, "origin/main"];
        let (code, out, err) = self.git(&argv, 180).await?;
        if code != 0 {
            let why = format!("작업 트리를 만들지 못했어요: {}", rules::detail(code, &out, &err));
            return self.failed_with(task, &why).await;
        }
        copy_sdk_path(&self.places.checkout, &worktree).map_err(|wrong| failed(wrong.to_string()))?;
        if let Err(wrong) = copy_native(&self.places.checkout, &worktree).await {
            return self.briefless(task, wrong).await;
        }
        let open = self.files_of(self.open_prs().await?.unwrap_or_default())?;
        let written = write_text(&worktree.join(".velody-brief.md"), &rules::build_brief(&brief(&task), &task.title, &open));
        let written = match written {
            Ok(()) => self.exclude(&task).await,
            Err(wrong) => Err(wrong),
        };
        if let Err(wrong) = written {
            return self.briefless(task, wrong).await;
        }
        self.launch(task, ".velody-brief.md", &[]).await
    }

    /// The open pull requests, as the brief names them.
    fn files_of(&self, prs: HashMap<i64, Map<String, Value>>) -> Result<String, Stop> {
        let read = prs.into_iter().map(|(number, pr)| PullRequest::deserialize(Value::Object(pr)).map(|pr| (number, pr)));
        Ok(rules::pr_files(&read.collect::<Result<_, _>>()?))
    }

    /// The name of the tab of its implementer (`_label`).
    #[must_use]
    pub fn label(&self, task: &DevTask) -> String {
        format!("벨로디 개발 #{}", rules::issue(task.issue_number))
    }

    /// The model that writes the app (`model_choice.chosen("app")`).
    fn app_model(&self) -> Result<String, Stop> {
        let path = self.core.config.home.join(".config/velody/models.json");
        let stored = match fs::read(&path) {
            Ok(bytes) => {
                let said = String::from_utf8(bytes).map_err(|wrong| failed(os::not_utf8(wrong.as_bytes())))?;
                let stored: Value = serde_json::from_str(&said)
                    .map_err(|wrong| failed(velody_logic::py::json::loads_error(&said).unwrap_or_else(|| wrong.to_string())))?;
                let Value::Object(stored) = stored else { return Err(raised("the models file holds no object")) };
                stored
            }
            Err(wrong) if wrong.kind() == io::ErrorKind::NotFound => Map::new(),
            Err(wrong) => return Err(failed(os::error(&wrong, &path))),
        };
        model_choice::current(stored).get("app").map(value::str).ok_or_else(|| raised("no model for app"))
    }

    async fn launch(&self, mut task: DevTask, brief: &str, more: &[&str]) -> Result<DevTask, Stop> {
        let label = self.label(&task);
        let model = format!("opencodex/{}", self.app_model()?);
        let brief = format!("@{brief}");
        let argv: Vec<&str> = ["rex", "session", "new", &label, "--json", "--keep-open", "--cwd", &task.worktree, "--", "omp", "-p"]
            .into_iter()
            .chain(more.iter().copied())
            .chain(["--no-title", "--auto-approve", "--model", &model, "--thinking", "high", &brief])
            .collect();
        let (code, out, err) = self.rex(&argv).await?;
        if code != 0 {
            let why = format!("구현 에이전트를 시작하지 못했어요: {}", rules::detail(code, &out, &err));
            return self.failed_with(task, &why).await;
        }
        task.stage = "implementing".to_owned();
        task.approval_head.clear();
        task.refreshed_head.clear();
        task.heads.clear();
        task.approved_at = 0.0;
        task.error.clear();
        task.given = std::mem::take(&mut task.waiting); // it stands in the brief
        task.handed = std::mem::take(&mut task.found);
        self.save(&mut task, true).await?;
        Ok(task)
    }

    /// Gives a task more to do. While its implementer works the words wait; else the same conversation goes on at once.
    /// `None` when nothing can be added to it any more, which is so from the moment he has agreed to it.
    ///
    /// # Errors
    /// What launching raises.
    pub async fn follow_up(&self, task_id: &str, words: &str) -> Result<Option<DevTask>, Stop> {
        let _held = self.lock.enter().await;
        let Some(mut task) = self.load(task_id).await?.filter(|task| {
            !task.unsure()
                && task.merged_sha.is_empty()
                && !["asked", "applying", "merged", "released", "closed"].contains(&task.stage.as_str())
        }) else {
            return Ok(None);
        };
        task.waiting.push(words.to_owned());
        task.said.push(words.to_owned());
        task.repairs = 0;
        task.mended = false; // that is new work, and it is reviewed again
        task.left.clear();
        task.unaccounted = false;
        if UNDECIDED.contains(&task.stage.as_str()) {
            if self.over(&task).await? {
                return self.resume_held(task, "").await.map(Some);
            }
            task.stage = "implementing".to_owned(); // its program is about to end, or Rex does not answer: `poll` goes on then
        }
        self.save(&mut task, true).await?;
        Ok(Some(task))
    }

    /// The next turn, in the same conversation (`omp --continue`), worktree and pull request.
    ///
    /// # Errors
    /// What launching raises.
    pub async fn resume(&self, task: DevTask, reason: &str) -> Result<DevTask, Stop> {
        let _held = self.lock.enter().await;
        self.resume_held(task, reason).await
    }

    /// `resume` of one who holds the lock.
    pub(crate) async fn resume_held(&self, mut task: DevTask, reason: &str) -> Result<DevTask, Stop> {
        if task.branch.is_empty() {
            return self.begin(task).await;
        }
        self.close_tabs(&task).await?;
        let worktree = PathBuf::from(&task.worktree);
        if !worktree.is_dir() {
            self.git(&["fetch", "origin", &task.branch], 120).await?;
            let (code, out, err) = self.git(&["worktree", "add", &task.worktree, &task.branch], 180).await?;
            if code != 0 {
                let why = format!("작업 트리를 만들지 못했어요: {}", rules::detail(code, &out, &err));
                return self.failed_with(task, &why).await;
            }
            copy_sdk_path(&self.places.checkout, &worktree).map_err(|wrong| failed(wrong.to_string()))?;
        }
        let written = match copy_native(&self.places.checkout, &worktree).await {
            Ok(()) => {
                let result = worktree.join(".velody-result.json");
                match fs::remove_file(&result) {
                    Err(wrong) if wrong.kind() != io::ErrorKind::NotFound => Err(io::Error::other(os::error(&wrong, &result))),
                    _ => write_text(&worktree.join(".velody-followup.md"), &rules::build_followup(&brief(&task), reason)),
                }
            }
            Err(wrong) => Err(wrong),
        };
        let written = match written {
            Ok(()) => self.exclude(&task).await,
            Err(wrong) => Err(wrong),
        };
        if let Err(wrong) = written {
            return self.briefless(task, wrong).await;
        }
        task.round = task.round.saturating_add(1);
        self.launch(task, ".velody-followup.md", &["--continue"]).await
    }

    /// The tabs there are (`_tabs`); `None` when Rex does not say.
    ///
    /// # Errors
    /// What running `rex` raises.
    pub async fn tabs(&self) -> Result<Option<Listed>, Stop> {
        let (code, out, _) = self.rex(&["rex", "ls", "--json"]).await?;
        if code != 0 {
            return Ok(None);
        }
        let Ok(mut said) = serde_json::from_str::<Value>(&out) else { return Ok(None) };
        let Some(Value::Array(sessions)) = said.get_mut("sessions").map(Value::take) else { return Ok(None) };
        Ok(sessions.into_iter().map(|session| if let Value::Object(session) = session { Some(session) } else { None }).collect())
    }

    /// What Rex says of the process of every block of a tab; `None` when that cannot be told, also when it names no block.
    ///
    /// # Errors
    /// What running `rex` raises.
    pub async fn processes(&self, session_id: &str) -> Result<Option<Listed>, Stop> {
        let (code, out, _) = self.rex(&["rex", "block", "ls", "-s", session_id, "--json"]).await?;
        if code != 0 {
            return Ok(None);
        }
        let Ok(said) = serde_json::from_str::<Value>(&out) else { return Ok(None) };
        let Value::Object(mut said) = said else { return Err(raised("rex names blocks in no object")) };
        let blocks = match said.remove("blocks").filter(value::truthy) {
            None => Vec::new(),
            Some(Value::Array(blocks)) => blocks,
            Some(_) => return Err(raised("rex names blocks in no list")),
        };
        let mut found = Vec::with_capacity(blocks.len());
        for block in blocks {
            let Value::Object(block) = block else { return Err(raised("rex names a block that is no object")) };
            let id = block.get("block_id").map_or_else(|| "None".to_owned(), value::str);
            let (code, out, _) = self.rex(&["rex", "block", "call", "-s", session_id, "-b", &id, "process"]).await?;
            if code != 0 {
                return Ok(None);
            }
            let Ok(process) = serde_json::from_str::<Value>(&out) else { return Ok(None) };
            let Value::Object(process) = process else { return Err(raised("rex tells a process that is no object")) };
            found.push(process);
        }
        Ok((!found.is_empty()).then_some(found))
    }

    /// Whether no program at all runs in the tab, his own included; `None` when that cannot be told.
    ///
    /// # Errors
    /// What running `rex` raises.
    pub async fn exited(&self, session_id: &str) -> Result<Option<bool>, Stop> {
        let Some(processes) = self.processes(session_id).await? else { return Ok(None) };
        if processes.iter().any(|process| has(process, "child") || has(process, "foreground")) {
            return Ok(Some(false));
        }
        Ok(processes.iter().all(|process| has(process, "last_exit")).then_some(true))
    }

    /// Kills the tab if its label is one of `labels` and no program runs in it; whether Rex has done it.
    async fn kill_if_over(&self, session: &Map<String, Value>, labels: &HashSet<String>) -> Result<bool, Stop> {
        if !session.get("label").and_then(Value::as_str).is_some_and(|label| labels.contains(label)) {
            return Ok(false);
        }
        let id = session.get("session_id");
        if self.exited(&id.map_or_else(|| "None".to_owned(), value::str)).await? != Some(true) {
            return Ok(false);
        }
        let Some(id) = id.and_then(Value::as_str) else { return Err(raised("rex names a tab without an id")) };
        Ok(self.rex(&["rex", "session", "kill", id]).await?.0 == 0)
    }

    /// Closes what an earlier turn has left. A tab in which anything still runs stays: he may have opened it there.
    async fn close_tabs(&self, task: &DevTask) -> Result<(), Stop> {
        let labels = HashSet::from([self.label(task)]);
        for session in self.tabs().await?.unwrap_or_default() {
            self.kill_if_over(&session, &labels).await?;
        }
        Ok(())
    }

    /// Closes the tabs of this loop whose program has ended and whose task has what came of it on record. Returns how many.
    ///
    /// # Errors
    /// What Rex raises.
    pub async fn tidy(&self) -> Result<usize, Stop> {
        let mut done = HashSet::new();
        for task in self.all().await? {
            if task.issue_number.is_none_or(|number| number == 0) {
                continue;
            }
            if !["implementing", "issue_opened", "planned"].contains(&task.stage.as_str()) {
                done.insert(self.label(&task));
            }
            if task.stage != "reviewing" {
                done.insert(self.review_label(&task));
            }
        }
        let mut closed: usize = 0;
        for session in self.tabs().await?.unwrap_or_default() {
            closed = closed.saturating_add(usize::from(self.kill_if_over(&session, &done).await?));
        }
        Ok(closed)
    }

    /// The tasks that new words may still belong to.
    ///
    /// # Errors
    /// When they cannot be read.
    pub async fn open_tasks(&self, prs: &HashMap<i64, Map<String, Value>>) -> Result<Vec<DevTask>, Stop> {
        let mut under_way = self.all().await?;
        under_way.retain(|task| ["queued", "implementing", "reviewing", "applying"].contains(&task.stage.as_str()));
        under_way.append(&mut self.undecided(prs).await?);
        Ok(under_way)
    }

    /// What waits for his decision, the oldest first: changes ready to apply, those that gave up with their pull request
    /// still open, and those that may have been merged.
    async fn undecided(&self, prs: &HashMap<i64, Map<String, Value>>) -> Result<Vec<DevTask>, Stop> {
        let mut found = self.all().await?;
        found.retain(|task| {
            matches!(task.stage.as_str(), "asked" | "awaiting_approval")
                || task.stage == "failed" && (task.unsure() || task.pr_number.is_some_and(|pr| prs.contains_key(&pr)))
        });
        found.sort_by_key(|task| task.issue_number.unwrap_or_default());
        Ok(found)
    }

    /// # Errors
    /// When they cannot be written.
    pub async fn set_twins(&self, twins: IndexMap<String, Vec<String>>) -> Result<(), Stop> {
        let _held = self.lock.enter().await;
        for mut task in self.all().await? {
            let same = twins.get(&task.id).map_or(&[][..], Vec::as_slice);
            if UNDECIDED.contains(&task.stage.as_str()) && task.twins != same {
                task.twins = same.to_vec();
                self.save(&mut task, false).await?;
            }
        }
        Ok(())
    }

    /// A change whose pull request is sound after all waits for his decision again.
    ///
    /// # Errors
    /// When it cannot be written.
    pub async fn reopen(&self, task_id: &str) -> Result<Option<DevTask>, Stop> {
        let _held = self.lock.enter().await;
        let Some(mut task) = self.load(task_id).await?.filter(|task| {
            task.stage == "failed" && task.pr_number.is_some_and(|pr| pr != 0) && !task.unsure() && task.merged_sha.is_empty()
        }) else {
            return Ok(None);
        };
        task.stage = "awaiting_approval".to_owned();
        task.error.clear();
        self.save(&mut task, true).await?;
        Ok(Some(task))
    }

    /// Every open pull request by number; `None` when GitHub cannot be asked (nothing is concluded then).
    ///
    /// # Errors
    /// What running `gh` raises.
    pub async fn open_prs(&self) -> Result<Option<HashMap<i64, Map<String, Value>>>, Stop> {
        let argv = [
            "gh",
            "pr",
            "list",
            "-R",
            &self.places.repo,
            "--state",
            "open",
            "--limit",
            "100",
            "--json",
            "number,headRefName,isCrossRepository,mergeable,statusCheckRollup,files",
        ];
        let (code, out, _) = self.there(&argv, 60).await?;
        if code != 0 {
            return Ok(None);
        }
        Ok(serde_json::from_str::<Value>(&out).ok().and_then(by_number))
    }
}

/// `{int(pr["number"]): pr for pr in listed}`; `None` where Python raises `ValueError`, `TypeError` or `KeyError`.
fn by_number(listed: Value) -> Option<HashMap<i64, Map<String, Value>>> {
    let prs = match listed {
        Value::Array(prs) => prs,
        Value::Object(map) if map.is_empty() => Vec::new(),
        Value::String(said) if said.is_empty() => Vec::new(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => return None,
    };
    prs.into_iter()
        .map(|pr| {
            let Value::Object(pr) = pr else { return None };
            Some((rules::whole(pr.get("number")?)?, pr))
        })
        .collect()
}
