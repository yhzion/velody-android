//! One request on stdin and one result or error on stdout. The watcher uses its separate `group` line protocol.

use super::files::{self, ARCHIVES};
use super::{Kind, LONG, invalid, short};
use crate::premium_scout::{self, Consult};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use velody_out::run::{self, CollectSpec, CommandSpec, OutputData, StderrSpec};

const LISTED: usize = 100;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum State {
    Incomplete,
    #[serde(alias = "approved")]
    Candidate,
    Refused,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Blocker {
    pub stage: String,
    pub rule: String,
    pub what: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub till: Option<i64>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Prepared {
    pub state: State,
    pub blockers: Vec<Blocker>,
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub conflicts: Vec<Value>,
}

impl Prepared {
    pub(super) fn absent(why: &str) -> Self {
        let blocker = Blocker { stage: "request".into(), rule: "not_prepared".into(), what: why.into(), from: None, till: None };
        Self { state: State::Incomplete, blockers: vec![blocker], count: 1, conflicts: Vec::new() }
    }

    /// Keep stage order and the full count, but not the ledger's decision, package or private links.
    pub(super) fn summary(mut self) -> Self {
        self.count = self.count.max(self.blockers.len());
        let mut stages = BTreeMap::new();
        self.blockers.retain(|b| {
            let index = stages.len();
            let (_, count) = stages.entry(b.stage.clone()).or_insert((index, 0_usize));
            *count = count.saturating_add(1);
            *count <= LISTED
        });
        self.blockers.sort_by_key(|b| stages.get(&b.stage).map(|&(index, _)| index));
        self.conflicts.truncate(LISTED);
        self
    }
}

/// `premium_build::prepare` reports incomplete and refused as data. Storage failures are errors and get another night.
pub trait Prepare {
    fn prepare(&self, folder: &Path, request: &Value, archives: &[(String, String)]) -> impl Future<Output = io::Result<Value>>;
}

/// The Rust premium-build CLI is a sibling program. It is not required for `propose` or `discover`.
pub struct BuildProgram(pub PathBuf);

impl Prepare for BuildProgram {
    async fn prepare(&self, folder: &Path, request: &Value, archives: &[(String, String)]) -> io::Result<Value> {
        // Never let the CLI reopen an edited operator request. A relative archive in the snapshot is equivalent to
        // an override but also handles IDs containing '=' and keeps the source names out of the process list.
        let mut snapshot = request.clone();
        let sources = snapshot.get_mut("sources").and_then(Value::as_array_mut).ok_or_else(|| invalid("no sources"))?;
        let mut overrides: BTreeMap<_, _> = archives.iter().map(|(name, file)| (name.as_str(), Path::new(file))).collect();
        for source in sources {
            let Some(id) = source.get("id").and_then(Value::as_str) else { return Err(invalid("no source ID")) };
            if let Some(file) = overrides.remove(id) {
                let file = file.strip_prefix(folder).map_err(|_outside| invalid("archive outside of the folder"))?;
                source.as_object_mut().ok_or_else(|| invalid("not a source"))?.insert("archive".into(), json!(file));
            }
        }
        if !overrides.is_empty() {
            return Err(invalid("unknown archive source"));
        }
        let input = files::BuildInput::open(folder)?;
        let name = input.save(&snapshot)?;
        let argv = vec![
            self.0.clone().into_os_string(),
            "premium-build".into(),
            "prepare".into(),
            folder.into(),
            "--request".into(),
            name.into_os_string(),
        ];
        // Inherit the worker's process group so cancellation reaches the build as well.
        let spec = CollectSpec {
            command: CommandSpec { argv, program_label: Some("premium-build"), ..CommandSpec::default() },
            timeout: Some(Duration::from_secs(1800)),
            max_bytes: Some(32 << 20),
            stderr: StderrSpec::Null,
            ..CollectSpec::default()
        };
        let done = run::collect(&spec).await.map_err(|e| io::Error::other(format!("premium-build: {}", e.name())))?;
        if done.truncated {
            return Err(invalid("the preparation report is too long"));
        }
        let Some(OutputData::Bytes(bytes)) = done.stdout else { return Err(invalid("premium-build gave no report")) };
        if bytes.is_empty() {
            return Err(invalid("premium-build ended without a report"));
        }
        let report: Value = serde_json::from_slice(&bytes)?;
        match (done.exit.code, report.get("state").and_then(Value::as_str)) {
            (Some(0), Some("candidate" | "approved")) | (Some(1), Some("incomplete")) | (Some(2), Some("refused")) => Ok(report),
            _ => Err(invalid("premium-build ended without a matching report")),
        }
    }
}

#[derive(Deserialize)]
struct Handoff {
    folder: PathBuf,
    request: Value,
    archives: BTreeMap<String, PathBuf>,
}

fn private(folder: &Path) -> io::Result<PathBuf> {
    if folder.is_symlink() || !folder.is_dir() {
        return Err(invalid("the recording is not a private folder"));
    }
    folder.canonicalize()
}

async fn prepare(build: &impl Prepare, given: Value) -> io::Result<Value> {
    let Handoff { folder, request, mut archives } = serde_json::from_value(given)?;
    let folder = private(&folder)?;
    let (current, sources) = files::request(&folder)?;
    if current != request {
        return Err(invalid("request.json changed before preparation"));
    }
    let mut checked = Vec::new();
    for source in sources {
        let Some(file) = archives.remove(&source.id) else { continue };
        let name = file.strip_prefix(&folder).ok().and_then(Path::to_str).ok_or_else(|| invalid("archive outside of the folder"))?;
        let allowed = if source.archive.is_some() {
            source.archive(&folder)?
        } else if source.video.is_some() {
            Some(folder.join("measured").join(source.measured()))
        } else {
            None
        };
        if allowed.as_ref() != Some(&file) || files::local(&folder, name, ARCHIVES)?.as_ref() != Some(&file) {
            return Err(invalid("archive does not belong to this source"));
        }
        checked.push((source.id, file.to_str().ok_or_else(|| invalid("archive name is not UTF-8"))?.to_owned()));
    }
    if !archives.is_empty() {
        return Err(invalid("unknown archive source"));
    }
    let report = build.prepare(&folder, &request, &checked).await?;
    Ok(serde_json::to_value(Prepared::deserialize(report)?.summary())?)
}

/// Discovery requires a live operator opt-in even if this worker is invoked directly or the request changed after scheduling.
async fn work(kind: &str, given: Value, build: &impl Prepare, service: &impl Consult) -> io::Result<Value> {
    match kind {
        "prepare" => prepare(build, given).await,
        "propose" => {
            let manifest = given.get("manifest").ok_or_else(|| invalid("no manifest"))?;
            let summary = given.get("summary").ok_or_else(|| invalid("no summary"))?;
            premium_scout::propose(service, manifest, summary).await
        }
        "discover" => {
            let folder = given.get("folder").and_then(Value::as_str).ok_or_else(|| invalid("no folder"))?;
            let (current, _) = files::request(&private(Path::new(folder))?)?;
            let manifest = given.get("manifest").ok_or_else(|| invalid("no manifest"))?;
            if current.get("discover") != Some(&Value::Bool(true)) || current.get("manifest") != Some(manifest) {
                return Err(invalid("discovery was not requested for this manifest"));
            }
            premium_scout::discover(service, manifest).await
        }
        _ => Err(invalid("expected prepare, propose or discover")),
    }
}

/// No diagnostic, including bad input, escapes the envelope onto stdout.
pub async fn answer(kind: &str, input: &[u8], build: &impl Prepare, service: &impl Consult) -> Value {
    let result = async {
        if input.len() > files::MAX_JSON {
            return Err(invalid("its request is too long"));
        }
        let result = work(kind, serde_json::from_slice(input)?, build, service).await?;
        let answer = json!({"result": result});
        if velody_logic::py::num::json_dumps(&answer, true, false, false).len() > LONG {
            return Err(invalid("its answer is too long"));
        }
        Ok(answer)
    }
    .await;
    result.unwrap_or_else(|e| json!({"error": short(&e.to_string())}))
}

pub(super) fn result(kind: Kind, bytes: &[u8]) -> io::Result<Value> {
    if bytes.len() > LONG {
        return Err(invalid("its answer is too long"));
    }
    let absent = || invalid("it ended without an answer");
    if kind == Kind::Measure {
        for row in serde_json::Deserializer::from_slice(bytes).into_iter::<Value>() {
            let mut row = row.map_err(|_malformed| absent())?;
            if let Some(group) = row.get_mut("group") {
                if group.get("file").and_then(Value::as_str).is_none_or(str::is_empty) {
                    return Err(invalid(group.get("error").and_then(Value::as_str).unwrap_or("the watcher has left no measurement")));
                }
                return Ok(group.take());
            }
        }
        return Err(invalid("the watcher is gone"));
    }
    let mut answer: Value = serde_json::from_slice(bytes).map_err(|_malformed| absent())?;
    if let Some(why) = answer.get("error") {
        return Err(invalid(why.as_str().unwrap_or("invalid worker error")));
    }
    if velody_logic::py::num::json_dumps(&answer, true, false, false).len() > LONG {
        return Err(invalid("its answer is too long"));
    }
    answer.get_mut("result").map(Value::take).ok_or_else(absent)
}
