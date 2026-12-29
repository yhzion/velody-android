//! G25, delivery and the roll's receipts (`dev_delivery.py`): evidence for one publication. Manual publishers and the voice
//! loop take the same repository flock.
//!
//! `dev_delivery.Delivery` and its `Publications` hold nothing but the loop they belong to: they are parts of it. What a tag,
//! a release, a record and a receipt say is `velody_logic::dev_delivery`'s.

use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use velody_logic::dev_delivery::{self as rules, Records, Rolled};
use velody_logic::py::{num::Scalar, os, raised::Raised, text, value};
use velody_logic::sys;
use velody_serve::Stop;

use crate::dev::r#loop::{caught, failed, resolved};
use crate::dev::{DevLoop, DevTask};
use crate::passed::{PublishTurn, Undelivered};

const MAX_TAG_PUSHES: u32 = 3;

impl From<Stop> for Undelivered {
    fn from(stop: Stop) -> Self {
        Self::Stop(stop)
    }
}

fn held(words: impl Into<String>) -> Undelivered {
    Undelivered::Held(words.into())
}

fn pending(words: impl Into<String>) -> Undelivered {
    Undelivered::Pending(words.into())
}

/// An `OSError` of a file: `approve` and `release_status` take it as `Held`.
fn os_held(path: &Path) -> impl FnOnce(io::Error) -> Undelivered {
    move |wrong| Undelivered::Held(os::error(&wrong, path))
}

impl From<Raised> for Undelivered {
    fn from(wrong: Raised) -> Self {
        match wrong {
            Raised::Ours("PublicationPending", words) => Self::Pending(words),
            Raised::Ours(_, words) => Self::Held(words),
            Raised::Python(name @ ("JSONDecodeError" | "ValueError" | "UnicodeDecodeError")) => Self::Held(name.to_owned()),
            Raised::Python(name) => Self::Stop(Stop::Failed(name.into())),
            Raised::Pattern(wrong) => Self::Stop(Stop::Failed(wrong.to_string().into())),
        }
    }
}

/// `json.loads(path.read_text())`; `None` when the file is not there.
fn read_json(path: &Path) -> Result<Option<(String, Value)>, Undelivered> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(wrong) if wrong.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(wrong) => return Err(held(os::error(&wrong, path))),
    };
    let said = String::from_utf8(bytes).map_err(|wrong| held(os::not_utf8(wrong.as_bytes())))?;
    let said = os::newlines(said);
    let read = serde_json::from_str(&said)
        .map_err(|wrong| held(velody_logic::py::json::loads_error(&said).unwrap_or_else(|| wrong.to_string())))?;
    Ok(Some((said, read)))
}

fn read_records(path: &Path) -> Result<Records, Undelivered> {
    Ok(match read_json(path)? {
        Some((said, _)) => Records::read(&said)?,
        None => Records::default(),
    })
}

/// `_receipt`: what `roll.py` wrote; nothing when there is none.
fn receipt(path: &Path) -> Result<Map<String, Value>, Undelivered> {
    match read_json(path)? {
        None => Ok(Map::new()),
        Some((_, Value::Object(receipt))) => Ok(receipt),
        Some(_) => Err(held("unreadable roll receipt")),
    }
}

/// `number(tag)`: the parts of a version, to put versions in their order.
fn version_number(tag: &str) -> Vec<(usize, &str)> {
    let parts = tag.get(1..).unwrap_or_default().split('.');
    parts.map(|part| part.trim_start_matches('0')).map(|part| (part.len(), part)).collect()
}

fn commit_of(run: Option<&Map<String, Value>>) -> Option<&str> {
    run?.get("headSha")?.as_str()
}

fn is(run: Option<&Map<String, Value>>, key: &str, want: &[&str]) -> bool {
    run.and_then(|run| run.get(key)).and_then(Value::as_str).is_some_and(|said| want.contains(&said))
}

/// `open("a")`, for a lock that lies beside what it guards.
fn lock_file(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new().append(true).create(true).open(path)
}

impl DevLoop {
    /// `owner--name` of the repository, as the files of its publications are named.
    fn repo_file(&self) -> String {
        self.places.repo.to_lowercase().replace('/', "--")
    }

    fn records_path(&self) -> PathBuf {
        self.places.state_dir.join("publications").join(format!("{}.json", self.repo_file()))
    }

    /// The turn of one publisher at a time, until the app is public (or its build failed), not until the server has rolled
    /// (`Publications.turn`). `Pending`: another has it.
    ///
    /// # Errors
    /// `Held` when the lock cannot be had at all.
    #[expect(clippy::unused_async, reason = "the frame declares it async")]
    pub async fn publish_turn(&self) -> Result<PublishTurn, Undelivered> {
        let path = self.places.state_dir.join(format!("{}.publish.lock", self.repo_file()));
        let lock = lock_file(&path).map_err(os_held(&path))?;
        match lock.try_lock() {
            Ok(()) => Ok(PublishTurn { lock }),
            Err(fs::TryLockError::WouldBlock) => Err(pending("another publisher has the turn")),
            Err(fs::TryLockError::Error(wrong)) => Err(held(os::error(&wrong, &path))),
        }
    }

    /// The lock that makes a decision of his durable while the publication turn is taken.
    pub(crate) async fn decision_lock(&self) -> Result<fs::File, Stop> {
        let path = self.places.state_dir.join(format!("{}.publish.decision", self.repo_file()));
        let wrong = {
            let path = path.clone();
            move |wrong: io::Error| failed(os::error(&wrong, &path))
        };
        let lock = lock_file(&path).map_err(wrong.clone())?;
        sys::blocking(move || lock.lock().map(|()| lock)).await?.map_err(wrong)
    }

    /// The versions that are reserved, by tag, as the file holds them (`Publications.records`).
    #[expect(clippy::unused_async, reason = "read as the other records are")]
    pub(crate) async fn book(&self) -> Result<Records, Undelivered> {
        read_records(&self.records_path())
    }

    /// The versions that are reserved, by tag (`Publications.records`).
    ///
    /// # Errors
    /// When they cannot be read.
    pub async fn publications(&self) -> Result<Map<String, Value>, Undelivered> {
        Ok(self.book().await?.0.into_iter().map(|(tag, item)| (tag, Value::Object(item))).collect())
    }

    fn save_records(&self, records: Records) -> Result<(), Undelivered> {
        let path = self.records_path();
        if let Some(folder) = path.parent() {
            match fs::DirBuilder::new().mode(0o700).create(folder) {
                Err(wrong) if wrong.kind() != io::ErrorKind::AlreadyExists || !folder.is_dir() => {
                    return Err(held(os::error(&wrong, folder)));
                }
                _ => {}
            }
        }
        let all: Map<String, Value> = records.0.into_iter().map(|(tag, item)| (tag, Value::Object(item))).collect();
        let written = serde_json::to_string_pretty(&all).map_err(|wrong| held(wrong.to_string()))?;
        sys::replace_file_unsynced(&path, 0o666, written.as_bytes()).map_err(os_held(&path))
    }

    fn clock_value(&self) -> Value {
        json!(self.now())
    }

    async fn reserve(&self, task: &DevTask, tag: &str) -> Result<Map<String, Value>, Undelivered> {
        let mut records = self.book().await?;
        let trial = task.trial == "pending";
        let (item, new) = records.reserve(tag, &task.merged_sha, &task.id, task.pin_latest, trial, self.clock_value())?;
        if new {
            self.save_records(records)?;
        }
        Ok(item)
    }

    /// `Publications.mark` of a release's course.
    async fn mark(&self, tag: &str, sha: &str, stage: &str) -> Result<Map<String, Value>, Undelivered> {
        let mut records = self.book().await?;
        let before = records.0.iter().find(|(had, _)| had == tag).and_then(|(_, item)| item.get("stage")).cloned();
        let item = records.mark(tag, sha, stage, "", self.clock_value())?;
        if before.as_ref().and_then(Value::as_str) != Some(stage) {
            self.save_records(records)?;
        }
        Ok(item)
    }

    async fn delivery_run(&self, argv: &[&str]) -> Result<(i64, String, String), Stop> {
        self.there(argv, 120).await
    }

    /// `_git`: what `git -C at …` wrote; a failure to reach the remote is pending, any other holds.
    async fn delivery_git(&self, args: &[&str], at: Option<&Path>) -> Result<String, Undelivered> {
        let at = at.unwrap_or(&self.places.checkout).to_string_lossy();
        let argv: Vec<&str> = ["git", "-C", &at].into_iter().chain(args.iter().copied()).collect();
        let (code, out, err) = self.delivery_run(&argv).await.map_err(stopped)?;
        if code != 0 {
            let verb = args.first().copied().unwrap_or_default();
            let said = [err, out].into_iter().find(|said| !said.is_empty());
            let said = said.unwrap_or_else(|| format!("git {verb}: exit {code}"));
            let words = text::slice_chars(text::strip(&said), None, Some(240));
            return Err(if matches!(verb, "fetch" | "ls-remote") { pending(words) } else { held(words) });
        }
        Ok(text::rstrip_of(&out, "\n").to_owned())
    }

    /// The commit of the tag on the remote, an annotated one peeled; empty when the remote has none.
    async fn remote(&self, tag: &str, expected: &str) -> Result<String, Undelivered> {
        let tagged = format!("refs/tags/{tag}");
        let peeled = format!("{tagged}^{{}}");
        let checkout = self.places.checkout.to_string_lossy();
        let argv = ["git", "-C", &checkout, "ls-remote", "--tags", "origin", &tagged, &peeled];
        let (code, out, err) = self.delivery_run(&argv).await.map_err(stopped)?;
        Ok(rules::remote(tag, expected, code, &out, &err)?)
    }

    async fn push_tag(&self, task: &mut DevTask, tag: &str) -> Result<(), Undelivered> {
        if task.tag_pushes >= MAX_TAG_PUSHES {
            return Err(pending(format!("{tag} 자동 푸시를 멈췄어요. 직접 확인해 주세요.")));
        }
        let sha = task.merged_sha.clone();
        let tagged = format!("refs/tags/{tag}");
        let checkout = self.places.checkout.to_string_lossy();
        let argv = ["git", "-C", &checkout, "rev-parse", "--verify", "--quiet", &tagged];
        let (code, mut out, err) = self.delivery_run(&argv).await.map_err(stopped)?;
        if code == 1 {
            self.delivery_git(&["tag", "-a", tag, &sha, "-m", &format!("Velody {tag}")], None).await?;
            out = self.delivery_git(&["rev-parse", "--verify", &tagged], None).await?;
        } else if code != 0 {
            return Err(held(if err.is_empty() { "태그를 확인하지 못했어요.".to_owned() } else { err }));
        }
        let object = text::strip(&out);
        if !rules::is_sha(object)? || self.delivery_git(&["rev-parse", "--verify", &format!("{object}^{{commit}}")], None).await? != sha {
            return Err(held(format!("로컬 태그 {tag}가 다른 커밋을 가리켜요.")));
        }
        // Push this exact object, not a local ref somebody can change between checking and pushing.
        task.tag_pushes = task.tag_pushes.saturating_add(1);
        self.save(task, false).await?; // a restart during push must not reset the budget
        let refspec = format!("{object}:{tagged}");
        let argv = ["git", "-C", &checkout, "push", "origin", &refspec];
        let (code, out, err) = self.delivery_run(&argv).await.map_err(stopped)?;
        if self.remote(tag, &sha).await?.is_empty() {
            // a lost reply to an accepted push is no failure
            let why = [err, out].into_iter().find(|said| !said.is_empty()).unwrap_or_else(|| code.to_string());
            return Err(pending(format!("태그 {tag}를 푸시하지 못했어요: {}", text::slice_chars(&why, None, Some(200)))));
        }
        Ok(())
    }

    /// Publishes the tag of a merged change.
    ///
    /// # Errors
    /// Why it cannot be done.
    pub async fn publish(&self, task: &mut DevTask) -> Result<(), Undelivered> {
        let sha = task.merged_sha.clone();
        self.delivery_git(&["fetch", "--no-tags", "origin", "main"], None).await?;
        self.delivery_git(&["merge-base", "--is-ancestor", &sha, "origin/main"], None).await?;
        // Even on recovery from a lost merge reply, the squash must be the exact checked tree.
        let checked = if task.refreshed_head.is_empty() { &task.approval_head } else { &task.refreshed_head };
        let argv = ["diff", "--quiet", "--no-ext-diff", "--ignore-submodules=none", checked, &sha, "--"];
        self.delivery_git(&argv, None).await?;
        let properties = self.delivery_git(&["show", &format!("{sha}:gradle.properties")], None).await?;
        let Some(version) = rules::app_version(&properties)?.map(str::to_owned) else {
            return Err(held("gradle.properties에서 VELODY_VERSION_NAME을 확인하지 못했어요."));
        };
        let tag = format!("v{version}");
        let on_remote = !self.remote(&tag, &sha).await?.is_empty();
        let previous = self.book().await?.0.iter().any(|(had, _)| *had == tag);
        let item = self.reserve(task, &tag).await?;
        let stage = item.get("stage").and_then(Value::as_str).unwrap_or_default();
        if !on_remote {
            if stage != "reserved" {
                return Err(held(format!("이미 발행한 태그 {tag}가 사라졌어요.")));
            }
            self.push_tag(task, &tag).await?;
        }
        if stage == "reserved" {
            self.mark(&tag, &sha, "published").await?;
        }
        let other = item.get("task").and_then(Value::as_str) != Some(&task.id);
        if on_remote && (!previous || other || matches!(stage, "released" | "build-failed")) {
            // A pre-existing publication has its own deployer. Observe it, never submit a second deployment.
            task.roll_started = true;
            if previous {
                task.approved_at = item.get("reserved_at").and_then(Scalar::of).unwrap_or_default();
            }
        }
        task.version = version;
        task.tag = tag;
        Ok(())
    }

    /// Whether `gh release view` shows the app of `tag` to everybody.
    async fn public(&self, tag: &str) -> Result<bool, Undelivered> {
        let argv = ["gh", "release", "view", tag, "-R", &self.places.repo, "--json", "tagName,isDraft,isPrerelease,assets"];
        let (code, out, _) = self.delivery_run(&argv).await.map_err(stopped)?;
        if code != 0 {
            return Ok(false);
        }
        let release = serde_json::from_str(&out)
            .map_err(|wrong| held(velody_logic::py::json::loads_error(&out).unwrap_or_else(|| wrong.to_string())))?;
        Ok(rules::public(tag, &release)?)
    }

    /// The newest run of `Release` of each tag, in the order GitHub names them; `None` when it does not say.
    async fn releases(&self, repo: &str) -> Result<Option<Vec<(String, Map<String, Value>)>>, Undelivered> {
        let argv =
            ["gh", "run", "list", "--workflow", "Release", "--limit", "20", "-R", repo, "--json", "headBranch,headSha,status,conclusion"];
        let (code, out, _) = self.delivery_run(&argv).await.map_err(stopped)?;
        if code != 0 {
            return Ok(None);
        }
        let runs: Value = serde_json::from_str(&out)
            .map_err(|wrong| held(velody_logic::py::json::loads_error(&out).unwrap_or_else(|| wrong.to_string())))?;
        let Value::Array(runs) = runs else { return Ok(None) };
        // newest first; do not free the turn on an earlier failure while a retry runs
        let mut latest: Vec<(String, Map<String, Value>)> = Vec::new();
        for run in runs {
            let Value::Object(run) = run else { continue };
            let Some(tag) = run.get("headBranch").and_then(Value::as_str) else { continue };
            if rules::is_tag(tag)? && !latest.iter().any(|(had, _)| had == tag) {
                latest.push((tag.to_owned(), run));
            }
        }
        Ok(Some(latest))
    }

    /// Whether the app of the change is public. A release run alone is not publication; a higher number alone is not inclusion.
    ///
    /// # Errors
    /// Why that cannot be said.
    pub async fn app(&self, task: &mut DevTask) -> Result<(), Undelivered> {
        let Some(latest) = self.releases(&task.repo).await? else { return Ok(()) };
        let run_of = |tag: &str| latest.iter().find(|(had, _)| had == tag).map(|(_, run)| run);
        let own = task.tag.clone();
        let records = self.publications().await?;
        let record = records.get(&own);
        if record.is_some_and(|item| item.get("sha").and_then(Value::as_str) != Some(&task.merged_sha)) {
            return Err(held("publication target changed"));
        }
        let mut published = record.is_some_and(|item| item.get("stage").and_then(Value::as_str) == Some("published"));
        let first = run_of(&own);
        if published
            && commit_of(first) == Some(&task.merged_sha)
            && is(first, "status", &["completed"])
            && is(first, "conclusion", &["failure", "cancelled", "timed_out"])
            && self.remote(&own, "").await? == task.merged_sha
        {
            self.mark(&own, &task.merged_sha, "build-failed").await?;
            published = false;
        }
        let number = version_number(&own);
        let mut newer: Vec<&str> = latest.iter().map(|(tag, _)| tag.as_str()).filter(|tag| version_number(tag) > number).collect();
        newer.sort_by(|a, b| version_number(b).cmp(&version_number(a)));
        // Do not orphan the outstanding turn if a later workflow happens to finish first.
        if published {
            newer.clear();
        }
        for tag in std::iter::once(own.as_str()).chain(newer) {
            let run = run_of(tag);
            if !is(run, "status", &["completed"]) || !is(run, "conclusion", &["success"]) {
                continue;
            }
            let sha = self.remote(tag, "").await?;
            if sha.is_empty() || commit_of(run) != Some(&sha) {
                continue;
            }
            if tag == own {
                if sha != task.merged_sha {
                    continue;
                }
            } else {
                self.delivery_git(&["fetch", "--no-tags", "origin", &format!("refs/tags/{tag}")], None).await?;
                let checkout = self.places.checkout.to_string_lossy();
                let argv = ["git", "-C", &checkout, "merge-base", "--is-ancestor", &task.merged_sha, &sha];
                if self.delivery_run(&argv).await.map_err(stopped)?.0 != 0 {
                    continue;
                }
            }
            if !self.public(tag).await? {
                continue;
            }
            if record.is_some() && tag == own {
                self.mark(&own, &task.merged_sha, "released").await?;
            }
            task.version = tag.get(1..).unwrap_or_default().to_owned();
            task.app_sha = sha;
            task.stage = "released".to_owned();
            task.released_at = self.now();
            task.error.clear();
            return Ok(());
        }
        Ok(())
    }

    /// `roll.py` verifies equivalent inputs for untouched units; every restarted unit must have loaded `to`.
    async fn finished(&self, task: &DevTask, result: &Map<String, Value>) -> Result<bool, Undelivered> {
        match rules::rolled(result, task.approved_at.number(), self.now(), &task.merged_sha)? {
            Rolled::No => Ok(false),
            Rolled::Yes => Ok(true),
            Rolled::Holding(actual) => {
                self.delivery_git(&["merge-base", "--is-ancestor", &task.merged_sha, &actual], None).await?;
                self.delivery_git(&["merge-base", "--is-ancestor", &actual, "origin/main"], None).await?;
                Ok(true)
            }
        }
    }

    /// What the receipts say of the roll of this change; true when there is one of it.
    async fn read_receipts(&self, task: &mut DevTask, state: &Path) -> Result<bool, Undelivered> {
        let lock = state.join("roll.lock");
        let held_lock = lock_file(&lock).map_err(os_held(&lock))?;
        match held_lock.try_lock_shared() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Err(held("a roll holds its lock")),
            Err(fs::TryLockError::Error(wrong)) => return Err(held(os::error(&wrong, &lock))),
        }
        let target = task.merged_sha.clone();
        let latest = receipt(&state.join("roll.json"))?;
        let asked = |receipt: &Map<String, Value>| receipt.get("requested").and_then(Value::as_str) == Some(&target);
        let own = if asked(&latest) { None } else { Some(receipt(&state.join("rolls").join(format!("{target}.json")))?) };
        let found = own.as_ref().unwrap_or(&latest);
        let at = found.get("at").and_then(value::number);
        let Some(at) = at.filter(|at| asked(found) && task.approved_at.number() <= *at && *at <= self.now()) else { return Ok(false) };
        let failed = found.get("ok") == Some(&Value::Bool(false)) && found.get("exit").and_then(value::number) == Some(1.0);
        if failed {
            task.rollout = "failed".to_owned();
            task.roll_evidence.clone_from(found);
        } else if self.finished(task, found).await? {
            match own {
                None => {
                    task.rollout = "complete".to_owned();
                    task.roll_evidence = latest;
                }
                Some(own) => {
                    if self.finished(task, &latest).await? && latest.get("at").and_then(value::number).is_some_and(|last| last >= at) {
                        task.rollout = "complete".to_owned();
                        task.roll_evidence = own;
                        task.roll_evidence.insert("superseded_by".to_owned(), Value::Object(latest));
                    }
                }
            }
        }
        Ok(true)
    }

    /// Rolls the servers to it. Only `roll.py` writes results, under `roll.lock`, after checking what the services actually
    /// loaded.
    ///
    /// # Errors
    /// Why it cannot be done.
    pub async fn rollout(&self, task: &mut DevTask) -> Result<(), Undelivered> {
        if task.rollout != "waiting" {
            return Ok(());
        }
        let state = self.places.state_dir.parent().unwrap_or(&self.places.state_dir).to_owned();
        if self.read_receipts(task, &state).await? || task.roll_started {
            return Ok(());
        }
        // The gateway can itself be restarted by this unit. Record the intent before submitting it.
        task.roll_started = true;
        self.save(task, false).await?;
        let target = &task.merged_sha;
        let unit = format!("--unit=velody-roll-{target}");
        let script = self.places.checkout.join("deploy/roll.py").to_string_lossy().into_owned();
        let argv = [
            "systemd-run",
            "--user",
            "--collect",
            &unit,
            "--property=RestartForceExitStatus=2",
            "--property=RestartSec=30s",
            "/usr/bin/python3",
            &script,
            "--to",
            target,
        ];
        let (code, out, err) = self.delivery_run(&argv).await.map_err(stopped)?;
        if code != 0 {
            let why = [err, out].into_iter().find(|said| !said.is_empty()).unwrap_or_else(|| code.to_string());
            task.roll_evidence = Map::new();
            task.roll_evidence.insert("launch_error".to_owned(), text::slice_chars(&why, None, Some(240)).into());
        }
        Ok(())
    }

    /// The tree is the implementation tree of this task, nothing in it would be lost, and nobody is in it.
    async fn safe_tree(&self, task: &DevTask, tree: &Path, branch: &str) -> Result<(), Undelivered> {
        if tree.is_symlink() || !tree.join(".git").is_file() || self.delivery_git(&["symbolic-ref", "HEAD"], Some(tree)).await? != branch {
            return Err(held("not the linked implementation branch"));
        }
        let real = resolved(tree);
        let entry = format!("worktree {}\0HEAD {}\0branch {branch}", real.display(), task.approval_head);
        let listed = self.delivery_git(&["worktree", "list", "--porcelain", "-z"], None).await?;
        if !listed.split("\0\0").any(|one| one == entry) {
            return Err(held("worktree moved, locked or at a different tip"));
        }
        let remote = self.delivery_git(&["ls-remote", "--heads", "origin", branch], None).await?;
        let tip = if task.refreshed_head.is_empty() { &task.approval_head } else { &task.refreshed_head };
        if !remote.is_empty() && remote != format!("{tip}\t{branch}") {
            return Err(held("the remote branch has moved"));
        }
        let status = ["status", "--porcelain", "-z", "--untracked-files=all", "--ignored", "--ignore-submodules=none"];
        if !self.delivery_git(&status, Some(tree)).await?.is_empty() {
            return Err(held("local changes, ignored files or evidence"));
        }
        let files = self.delivery_git(&["ls-files", "-v", "-z"], Some(tree)).await?;
        if files.split('\0').any(|path| !path.is_empty() && !path.starts_with("H ")) {
            return Err(held("index hides worktree changes"));
        }
        let tabs = self.tabs().await.map_err(stopped)?;
        let label = self.label(task);
        let said = tree.to_string_lossy();
        let here = |tab: &Map<String, Value>| {
            tab.get("label").and_then(Value::as_str) == Some(&label) || tab.get("cwd").and_then(Value::as_str) == Some(&said)
        };
        if tabs.is_none_or(|tabs| tabs.iter().any(here)) {
            return Err(held("implementation tab not known to be gone"));
        }
        let (code, out, err) = self.delivery_run(&["lsof", "-nP", "+D", &said]).await.map_err(stopped)?;
        if code != 1 || !out.is_empty() || !err.is_empty() {
            return Err(held("worktree occupied or occupancy unknown"));
        }
        Ok(())
    }

    /// Takes away what a released task leaves. An implementation worktree is not a disposable review tree: what is uncertain
    /// stays for inspection.
    ///
    /// # Errors
    /// Why it cannot be done.
    pub async fn cleanup(&self, task: &mut DevTask) -> Result<(), Undelivered> {
        let number = velody_logic::dev_loop::issue(task.issue_number);
        let tree = self.places.wt_root.join(format!("dev-{number}"));
        let branch = format!("refs/heads/{}", task.branch);
        let head = task.approval_head.clone();
        if task.issue_number.is_none_or(|n| n == 0)
            || Some(task.worktree.as_str()) != tree.to_str()
            || !task.branch.starts_with(&format!("velody-dev/{number}-"))
            || !rules::is_sha(&head)?
            || !rules::is_sha(&task.merged_sha)?
        {
            return Err(held("worktree ownership or approved tip unknown"));
        }
        if task.stage != "released" || !rules::is_sha(&task.app_sha)? {
            return Err(held("no app commit on record"));
        }
        self.delivery_git(&["merge-base", "--is-ancestor", &task.merged_sha, &task.app_sha], None).await?;
        self.safe_tree(task, &tree, &branch).await?;
        // Squash merges need not contain the branch commit. Its *tree*, after the allowed refresh, must match.
        let settled = if task.refreshed_head.is_empty() { &head } else { &task.refreshed_head };
        self.delivery_git(&["merge-base", "--is-ancestor", &head, settled], None).await?;
        let argv = ["diff", "--quiet", "--no-ext-diff", "--ignore-submodules=none", settled, &task.merged_sha, "--"];
        self.delivery_git(&argv, None).await?;
        let folder = self.places.state_dir.join("bundles");
        match fs::DirBuilder::new().mode(0o700).create(&folder) {
            Err(wrong) if wrong.kind() != io::ErrorKind::AlreadyExists || !folder.is_dir() => {
                return Err(held(os::error(&wrong, &folder)));
            }
            _ => {}
        }
        let bundle = folder.join(format!("{}-{head}.bundle", task.id));
        if bundle.is_symlink() {
            return Err(held("unexpected bundle path"));
        }
        let said = bundle.to_string_lossy().into_owned();
        if !bundle.exists() {
            self.delivery_git(&["bundle", "create", &said, &branch], None).await?;
        }
        self.delivery_git(&["bundle", "verify", &said], None).await?;
        if self.delivery_git(&["bundle", "list-heads", &said], None).await? != format!("{head} {branch}") {
            return Err(held("bundle does not cover the approved tip"));
        }
        task.bundle = said;
        self.safe_tree(task, &tree, &branch).await?;
        self.delivery_git(&["worktree", "remove", &tree.to_string_lossy()], None).await?;
        task.worktree_removed = true;
        if self.delivery_git(&["rev-parse", "--verify", &branch], None).await? != head {
            return Err(held("worktree removed; branch has moved"));
        }
        self.delivery_git(&["branch", "-d", "--", &task.branch], None).await?;
        task.cleanup = "complete".to_owned();
        Ok(())
    }
}

/// What a program that could not be read is to whoever publishes: a `ValueError` holds, anything else goes on up.
fn stopped(stop: Stop) -> Undelivered {
    match caught(stop) {
        Ok(words) => Undelivered::Held(words),
        Err(stop) => Undelivered::Stop(stop),
    }
}
