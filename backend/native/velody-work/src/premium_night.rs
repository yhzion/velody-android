//! One private recording per morning. Measurements and advice never confer approval.

#[path = "premium_night/children.rs"]
mod children;
#[path = "premium_night/files.rs"]
mod files;
#[path = "premium_night/worker.rs"]
mod worker;

pub use children::{Children, Watcher};
pub use worker::{BuildProgram, Prepare, answer};

use files::{Pending, Source, digest, stamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use velody_logic::py::date::DateTime;
use velody_logic::{editions, sys};
use worker::{Prepared, State};

pub const MAX_INPUT: u64 = files::MAX_JSON as u64;
const LONG: usize = 1 << 20;
const TRIES: u32 = 3;
const MEASURE: u32 = 1;
const STOP: &str = "he needs the machine, or it is morning";
const ADVISORY: &str = "suggestions only: nothing here is checked, approved or used";

fn invalid(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.into())
}

fn short(why: &str) -> String {
    why.chars().take(300).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Measure,
    Prepare,
    Propose,
    Discover,
}

impl Kind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Measure => "measure",
            Self::Prepare => "prepare",
            Self::Propose => "propose",
            Self::Discover => "discover",
        }
    }

    fn limit(self) -> Duration {
        Duration::from_secs(match self {
            Self::Measure => 2700,
            Self::Prepare => 1800,
            Self::Propose => 300,
            Self::Discover => 60,
        })
    }
}

#[derive(Debug)]
pub enum Failure {
    Machine(String),
    Recording(String),
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::Recording(e.to_string())
    }
}

/// Dropping the returned future must stop the whole job. Machine failures do not spend the recording's attempts.
pub trait Runner {
    fn run(&mut self, kind: Kind, input: Vec<u8>, limit: Duration) -> impl Future<Output = Result<Vec<u8>, Failure>>;
}

/// Seconds since the epoch. The real clock advances monotonically from an initial wall-clock reading.
pub trait Clock {
    fn now(&self) -> f64;
    fn wait(&self, duration: Duration) -> impl Future<Output = ()>;
}

struct SystemClock {
    wall: f64,
    start: Instant,
}

impl SystemClock {
    fn new() -> Self {
        Self { wall: sys::wall_secs(), start: Instant::now() }
    }
}

impl Clock for SystemClock {
    fn now(&self) -> f64 {
        self.wall + self.start.elapsed().as_secs_f64()
    }
    async fn wait(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

struct Pass<'a, C, R, Q> {
    clock: &'a C,
    runner: &'a mut R,
    quiet: Q,
    end: f64,
    night: String,
}

impl<'a, C: Clock, R: Runner, Q: FnMut() -> bool> Pass<'a, C, R, Q> {
    fn new(clock: &'a C, runner: &'a mut R, quiet: Q, end: f64) -> io::Result<Self> {
        let night = DateTime::from_timestamp(end).map_err(|e| invalid(e.py_exception()))?.date().isoformat();
        Ok(Self { clock, runner, quiet, end, night })
    }

    async fn free(&mut self) -> bool {
        while self.clock.now() < self.end {
            if (self.quiet)() {
                return self.clock.now() < self.end;
            }
            self.clock.wait(remaining(self.end, self.clock.now(), 5.0)).await;
        }
        false
    }

    /// None means interrupted. A busy machine or the morning takes precedence over an ordinary timeout.
    async fn guarded(&mut self, kind: Kind, input: Vec<u8>) -> Option<Result<Vec<u8>, Failure>> {
        let now = self.clock.now();
        let limit = remaining(self.end, now, kind.limit().as_secs_f64());
        if limit.is_zero() {
            return None;
        }
        if input.len() > files::MAX_JSON {
            return Some(Err(Failure::Recording("its request is too long".into())));
        }
        let until = (now + limit.as_secs_f64()).min(self.end);
        let work = self.runner.run(kind, input, limit);
        tokio::pin!(work);
        loop {
            let pause = remaining(until, self.clock.now(), 1.0);
            let answer = tokio::select! {
                biased;
                result = &mut work => Some(result),
                () = self.clock.wait(pause) => None,
            };
            let now = self.clock.now();
            if now >= self.end || answer.is_none() && !(self.quiet)() {
                return None;
            }
            if now >= until {
                return Some(Err(Failure::Recording("it took too long".to_owned())));
            }
            if answer.is_some() {
                return answer;
            }
        }
    }

    /// Only completed attempts replace the row for this exact key. Persist each step before deriving the next.
    async fn take(&mut self, r: &mut Recording, step: Step) -> io::Result<Option<bool>> {
        let mut tries = r.row(&step).map_or(0, |row| row.tries);
        let pending = step.measurement.as_deref().map(|name| Pending::new(&r.folder, name)).transpose()?;
        let given = match &pending {
            Some(output) => json!({"group": {"video": step.given, "out": output.path(&r.folder)}}),
            None => {
                let mut given = step.given;
                given.as_object_mut().ok_or_else(|| invalid("invalid step input"))?.insert("folder".into(), json!(r.folder));
                given
            }
        };
        let _build_input = (step.kind == Kind::Prepare).then(|| files::BuildInput::open(&r.folder)).transpose()?;
        let Some(reply) = self.guarded(step.kind, serde_json::to_vec(&given)?).await else { return Ok(None) };
        let result = reply.and_then(|raw| worker::result(step.kind, &raw).map_err(Failure::from));
        if result.is_err() && !(self.quiet)() {
            return Ok(None);
        }
        let result = result.and_then(|result| finish(step.kind, result, pending.as_ref(), &r.folder, &self.night));
        let done = result.is_ok();
        let outcome = match result {
            Ok(result) => Outcome::Success { result },
            Err(Failure::Machine(why)) => Outcome::Failed { why: short(&why) },
            Err(Failure::Recording(why)) => {
                tries = tries.saturating_add(1);
                Outcome::Failed { why: short(&why) }
            }
        };
        r.history.steps.insert(step.name, Row { key: step.key, night: self.night.clone(), tries, outcome });
        r.keep()?;
        Ok(Some(done))
    }
}

fn remaining(end: f64, now: f64, cap: f64) -> Duration {
    Duration::try_from_secs_f64((end - now).min(cap)).unwrap_or_default()
}

fn finish(kind: Kind, result: Value, pending: Option<&Pending>, folder: &Path, night: &str) -> Result<Value, Failure> {
    match kind {
        Kind::Measure => {
            let output = pending.ok_or_else(|| invalid("missing measurement target"))?;
            if result.get("file").and_then(Value::as_str).map(Path::new) != Some(output.path(folder).as_path()) {
                return Err(Failure::Recording("the watcher has left no measurement".into()));
            }
            output.publish().map_err(|e| {
                if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData)
                    || e.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error())
                {
                    Failure::Recording("the watcher has left no measurement".into())
                } else {
                    Failure::Recording(e.to_string())
                }
            })?;
            let mut kept = serde_json::Map::new();
            for field in ["frames", "shots", "tracks", "rows", "camera", "crowded"] {
                kept.insert(field.to_owned(), result.get(field).cloned().unwrap_or_default());
            }
            Ok(Value::Object(kept))
        }
        Kind::Prepare => {
            let prepared = Prepared::deserialize(result).map_err(|e| invalid(format!("invalid preparation report: {e}")))?;
            Ok(serde_json::to_value(prepared.summary()).map_err(io::Error::from)?)
        }
        Kind::Propose => {
            let findings = result.get("findings").and_then(Value::as_array).ok_or_else(|| invalid("invalid proposal"))?;
            if result.get("advisory") != Some(&Value::Bool(true)) {
                return Err(invalid("not an advisory proposal").into());
            }
            files::write(folder, "suggested.json", &json!({"what": ADVISORY, "night": night, "propose": result}))?;
            if !findings.is_empty() && result.get("model").is_none_or(Value::is_null) {
                return Err(Failure::Recording("the model did not answer".into()));
            }
            Ok(Value::Bool(true))
        }
        Kind::Discover => {
            if !result.is_array() {
                return Err(invalid("invalid discovery report").into());
            }
            files::write(folder, "discovered.json", &json!({"what": ADVISORY, "night": night, "discover": result}))?;
            Ok(Value::Bool(true))
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Outcome {
    Success { result: Value },
    Failed { why: String },
}

#[derive(Deserialize, Serialize)]
struct Row {
    key: String,
    night: String,
    tries: u32,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct History {
    last: String,
    steps: BTreeMap<String, Row>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<State>,
    #[serde(skip_serializing_if = "Option::is_none")]
    missing: Option<Vec<String>>,
}

struct Recording {
    name: String,
    folder: PathBuf,
    request: Value,
    sources: Vec<Source>,
    history: History,
}

struct Step {
    kind: Kind,
    key: String,
    name: String,
    given: Value,
    measurement: Option<String>,
}

impl Step {
    fn new(kind: Kind, key: String, given: Value) -> Self {
        Self { kind, key, name: kind.name().into(), given, measurement: None }
    }

    fn output(&self, folder: &Path) -> Option<PathBuf> {
        match self.kind {
            Kind::Prepare => None,
            Kind::Measure => self.measurement.as_ref().map(|name| folder.join("measured").join(name)),
            Kind::Propose => Some(folder.join("suggested.json")),
            Kind::Discover => Some(folder.join("discovered.json")),
        }
    }
}

// Reconsider preparation and advice on rule changes, without invalidating unchanged videos.
static BUILD: LazyLock<Vec<String>> = LazyLock::new(|| {
    [
        option_env!("VELODY_SOURCE_ID").unwrap_or("premium-build-v1").as_bytes(),
        include_bytes!("../../velody-logic/src/formation.rs"),
        include_bytes!("../../velody-logic/src/formation/clip.rs"),
        include_bytes!("../../velody-logic/src/formation/together.rs"),
        include_bytes!("../../velody-logic/src/formation/stage.rs"),
        include_bytes!("../../velody-logic/src/editions.rs"),
        include_bytes!("../../velody-logic/src/stage_shots.rs"),
        include_bytes!("../../velody-logic/src/dance_review.rs"),
        include_bytes!("../../velody-logic/src/motion.rs"),
        include_bytes!("../../velody-logic/src/skeleton.rs"),
    ]
    .into_iter()
    .map(editions::sha)
    .collect()
});
static SCOUT: LazyLock<[String; 2]> = LazyLock::new(|| {
    [editions::sha(include_bytes!("premium_scout.rs")), editions::sha(include_bytes!("../../velody-logic/src/premium_scout.rs"))]
});

#[derive(Default)]
struct Evidence {
    archives: BTreeMap<String, PathBuf>,
    missing: Vec<(String, String)>,
}

impl Recording {
    fn read(root: &Path, name: String) -> io::Result<Self> {
        let folder = root.join(&name);
        let (request, sources) = files::request(&folder)?;
        let history = files::saved(&folder, "state.json")?;
        Ok(Self { name, folder, request, sources, history })
    }

    fn keep(&self) -> io::Result<()> {
        files::write(&self.folder, "state.json", &self.history)
    }

    fn manifest(&self) -> io::Result<&Value> {
        self.request.get("manifest").ok_or_else(|| invalid("no manifest"))
    }

    fn row(&self, step: &Step) -> Option<&Row> {
        self.history.steps.get(&step.name).filter(|row| row.key == step.key)
    }

    fn done(&self, step: &Step) -> bool {
        self.row(step).is_some_and(|row| match &row.outcome {
            Outcome::Success { result } => match step.kind {
                Kind::Measure | Kind::Prepare => result.is_object(),
                Kind::Propose | Kind::Discover => result == &Value::Bool(true),
            },
            Outcome::Failed { .. } => false,
        }) && step.output(&self.folder).is_none_or(|path| {
            !path.parent().is_some_and(Path::is_symlink) && path.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() != 0)
        })
    }

    fn over(&self, step: &Step, night: &str) -> bool {
        self.done(step)
            || self.row(step).is_some_and(|row| matches!(row.outcome, Outcome::Failed { .. }) && (row.night == night || row.tries >= TRIES))
    }

    fn measure(&self, source: &Source) -> io::Result<Option<Step>> {
        if source.archive.is_some() {
            return Ok(None);
        }
        let Some(video) = source.video(&self.folder)? else { return Ok(None) };
        let key = digest(&json!([MEASURE, source.video, stamp(&video)?]));
        Ok(Some(Step {
            kind: Kind::Measure,
            key,
            name: format!("measure {}", source.id),
            given: json!(video),
            measurement: Some(source.measured()),
        }))
    }

    fn known(&self) -> io::Result<Evidence> {
        let mut known = Evidence::default();
        for source in &self.sources {
            let found = if source.archive.is_some() {
                source.archive(&self.folder)?.ok_or("its measurement is not there")
            } else if let Some(step) = self.measure(source)? {
                if self.done(&step) {
                    step.output(&self.folder).ok_or("not measured yet")
                } else if let Some(Outcome::Failed { why }) = self.row(&step).map(|row| &row.outcome) {
                    Err(why.as_str())
                } else {
                    Err("not measured yet")
                }
            } else if source.video.is_some() {
                Err("its video is not there")
            } else {
                Err("neither a video nor a measurement")
            };
            match found {
                Ok(file) => {
                    known.archives.insert(source.id.clone(), file);
                }
                Err(why) => known.missing.push((source.id.clone(), why.to_owned())),
            }
        }
        Ok(known)
    }

    fn prepare(&self, known: &Evidence) -> io::Result<Step> {
        let stamps = known.archives.iter().map(|(id, f)| Ok((id, stamp(f)?))).collect::<io::Result<BTreeMap<_, _>>>()?;
        let key = digest(&json!([self.request, stamps, *BUILD]));
        Ok(Step::new(Kind::Prepare, key, json!({"request": self.request, "archives": known.archives})))
    }

    fn prepared(&self, step: &Step, known: &Evidence) -> io::Result<Prepared> {
        let mut told = match self.row(step).map(|row| &row.outcome) {
            Some(Outcome::Success { result }) => Prepared::deserialize(result)?,
            Some(Outcome::Failed { why }) => Prepared::absent(why),
            None => Prepared::absent("not yet"),
        };
        if told.state == State::Candidate && !known.missing.is_empty() {
            told.state = State::Incomplete;
        }
        Ok(told)
    }

    fn next(&self, night: &str) -> io::Result<Option<Step>> {
        for source in &self.sources {
            if let Some(step) = self.measure(source)?
                && !self.over(&step, night)
            {
                return Ok(Some(step));
            }
        }
        let known = self.known()?;
        let step = self.prepare(&known)?;
        if !self.over(&step, night) {
            return Ok(Some(step));
        }
        let told = self.prepared(&step, &known)?;
        if told.state == State::Candidate {
            return Ok(None);
        }
        let mut blockers: Vec<_> = known.missing.iter().map(|(id, why)| json!({"scope": "source", "id": id, "why": why})).collect();
        for b in told.blockers.iter().filter(|b| b.stage == "recovery") {
            let (scope, id) = b.what.split_once(' ').unwrap_or((&b.what, ""));
            if matches!(scope, "source" | "camera" | "member") {
                blockers.push(json!({"scope":scope, "id":id, "from":b.from, "till":b.till, "why":b.rule}));
            }
        }
        let given = json!({"manifest": self.manifest()?, "summary":{"blockers": blockers, "conflicts":told.conflicts}});
        let step = Step::new(Kind::Propose, digest(&json!([given, *SCOUT])), given);
        Ok((!self.over(&step, night)).then_some(step))
    }

    fn discovery(&self, night: &str) -> io::Result<Option<Step>> {
        if self.request.get("discover") != Some(&Value::Bool(true)) {
            return Ok(None);
        }
        let manifest = self.manifest()?;
        let key = digest(&json!([manifest.get("recording"), manifest.get("edition")]));
        let step = Step::new(Kind::Discover, key, json!({"manifest":manifest}));
        Ok((!self.over(&step, night)).then_some(step))
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Mark {
    night: String,
    recording: String,
    over: bool,
}

#[derive(Default, Serialize)]
struct Report {
    recording: String,
    did: Vec<String>,
    failed: Vec<String>,
    state: String,
    missing: Vec<String>,
    refused: BTreeMap<String, String>,
    stopped: &'static str,
}

/// Sort only names and dates. A folder of large requests must not make their combined size resident.
fn queue(root: &Path, report: &mut Report, clock: &impl Clock, end: f64) -> io::Result<Vec<(String, String)>> {
    let mut queue = Vec::new();
    for entry in fs::read_dir(root)? {
        if clock.now() >= end {
            report.stopped = STOP;
            return Ok(Vec::new());
        }
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else { continue };
        if name.starts_with('.') || entry.path().join("request.json").symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            continue;
        }
        match Recording::read(root, name.clone()) {
            Ok(r) => queue.push((r.history.last, name)),
            Err(e) => {
                report.refused.insert(name, short(&e.to_string()));
            }
        }
    }
    queue.sort_unstable();
    Ok(queue)
}

fn chosen(root: &Path, report: &mut Report, night: &str, clock: &impl Clock, end: f64) -> io::Result<Option<Recording>> {
    let mark: Mark = files::saved(root, "night.json")?;
    for (_, name) in queue(root, report, clock, end)? {
        if clock.now() >= end {
            report.stopped = STOP;
            break;
        }
        let resume = mark.night == night;
        if resume && (mark.over || mark.recording != name) {
            continue;
        }
        let mut r = Recording::read(root, name)?;
        if !resume {
            if r.next(night)?.is_none() {
                continue;
            }
            files::write(root, "night.json", &Mark { night: night.into(), recording: r.name.clone(), over: false })?;
        }
        if r.history.last != night {
            r.history.last = night.into();
            r.keep()?;
        }
        return Ok(Some(r));
    }
    Ok(None)
}

/// The caller supplies the private queue, clock and worker for isolated runs. `end` is the local morning as Unix seconds.
pub async fn night_with(
    root: &Path,
    quiet: impl FnMut() -> bool,
    end: f64,
    clock: &impl Clock,
    runner: &mut impl Runner,
) -> io::Result<Value> {
    let mut report = Report::default();
    if root.is_symlink() {
        report.stopped = "the folder of the recordings is a link";
        return Ok(json!(report));
    }
    if !root.is_dir() {
        return Ok(json!(report));
    }
    let root = root.canonicalize()?;
    let Some(_lock) = files::alone(&root)? else {
        report.stopped = "somebody else is at it";
        return Ok(json!(report));
    };
    let mut pass = Pass::new(clock, runner, quiet, end)?;
    if !pass.free().await {
        report.stopped = STOP;
        return Ok(json!(report));
    }
    let Some(mut r) = chosen(&root, &mut report, &pass.night, clock, end)? else { return Ok(json!(report)) };
    report.recording.clone_from(&r.name);
    while let Some(step) = r.next(&pass.night)? {
        if !pass.free().await {
            report.stopped = STOP;
            break;
        }
        let name = step.name.clone();
        match pass.take(&mut r, step).await? {
            Some(true) => report.did.push(name),
            Some(false) => report.failed.push(name),
            None => continue,
        }
    }
    let known = r.known()?;
    let prepared = r.prepared(&r.prepare(&known)?, &known)?;
    report.state = match prepared.state {
        State::Candidate => "candidate",
        State::Incomplete => "incomplete",
        State::Refused => "refused",
    }
    .to_owned();
    report.missing = known.missing.iter().map(|(id, why)| format!("{id}: {why}")).collect();
    r.history.state = Some(prepared.state);
    r.history.missing = Some(report.missing.clone());
    r.keep()?;
    if report.stopped.is_empty() {
        files::write(&root, "night.json", &Mark { night: pass.night, recording: r.name, over: true })?;
    }
    report.missing.extend(prepared.blockers.into_iter().map(|b| format!("{}: {}", b.rule, b.what)));
    Ok(json!(report))
}

/// A separate, non-waiting pass. It neither elects the nightly recording nor advances its place in the queue.
pub async fn discover_with(
    root: &Path,
    quiet: impl FnMut() -> bool,
    end: f64,
    clock: &impl Clock,
    runner: &mut impl Runner,
) -> io::Result<()> {
    if root.is_symlink() || !root.is_dir() || clock.now() >= end {
        return Ok(());
    }
    let root = root.canonicalize()?;
    let Some(_lock) = files::alone(&root)? else { return Ok(()) };
    let mut pass = Pass::new(clock, runner, quiet, end)?;
    for (_, name) in queue(&root, &mut Report::default(), clock, end)? {
        if clock.now() >= end {
            break;
        }
        let mut r = Recording::read(&root, name)?;
        if let Some(step) = r.discovery(&pass.night)? {
            if (pass.quiet)() && clock.now() < end {
                let _completed = pass.take(&mut r, step).await?;
            }
            break;
        }
    }
    Ok(())
}

pub fn root(data: &Path) -> io::Result<PathBuf> {
    let mut name = data.file_name().ok_or_else(|| invalid("no stage data directory"))?.to_owned();
    name.push("-premium");
    Ok(data.with_file_name(name))
}

fn installed_root() -> io::Result<PathBuf> {
    let data = std::env::var_os("CUE_DATA").map_or_else(|| sys::home_dir().join(".local/share/velody/stage"), PathBuf::from);
    root(&data)
}

pub async fn night(quiet: impl FnMut() -> bool, end: f64) -> io::Result<Value> {
    night_with(&installed_root()?, quiet, end, &SystemClock::new(), &mut Children::installed()?).await
}

pub async fn discover(quiet: impl FnMut() -> bool, end: f64) -> io::Result<()> {
    discover_with(&installed_root()?, quiet, end, &SystemClock::new(), &mut Children::installed()?).await
}
