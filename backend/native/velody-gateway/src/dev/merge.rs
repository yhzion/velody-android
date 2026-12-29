//! G24, the development loop: review, merge, release (the rest of `dev_loop.py`). Needs `loop` (G23) and `delivery`
//! (G25).
//!
//! Nothing is merged, published or closed on an answer that does not say so: what GitHub or Rex leave unsaid waits.

use std::collections::HashMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde_json::{Map, Value};
use velody_logic::dev_delivery as delivery_rules;
use velody_logic::dev_loop as rules;
use velody_logic::py::{num::Scalar, os, text, value};
use velody_out::{pr_refresh, temp};
use velody_serve::Stop;

use crate::actions::dev::proposal;
use crate::dev::r#loop::{Listed, caught, copy_native, failed, in_turn, read_json};
use crate::dev::{DevLoop, DevTask};
use crate::passed::Undelivered;
use crate::shared::{REVIEW_FILES, UNDECIDED};

const TARGET: &str = "velody.dev";
/// So long GitHub is asked what has come of a merge before he is asked what to do.
const UNSURE_S: f64 = 300.0;
/// So often an implementer is sent back to a pull request by itself, until he says something new about it.
const MOST_REPAIRS: u32 = 3;
/// How often one approval asks GitHub to merge.
const MOST_MERGES: u32 = 4;
const CLOSED_MEANWHILE: &str = "그사이 PR이 닫혀서 적용하지 않았어요.";
const MOVED: &str = "새로 올라온 내용이 있어서 적용하지 않았어요. 다시 보고 정해 주세요.";

/// What GitHub says of one pull request; empty when it says nothing.
type Seen = Map<String, Value>;

/// `str(found.get(key) or "")`
fn said(found: &Seen, key: &str) -> String {
    value::str_or(found.get(key), "")
}

/// One fault as the next brief tells it (`_in_words`); `None` for what Python raises over.
fn in_words(fault: &Value) -> Option<String> {
    rules::in_words(fault.as_object()?)
}

/// What the reviewers have written: the commit they looked at, and for each reviewer its faults, or nothing when it has
/// not said. `None` where Python raises `OSError`, `ValueError`, `KeyError`, `TypeError` or `AttributeError`.
fn read_reviews(faults: &Path) -> Option<(Value, Vec<Option<Vec<String>>>)> {
    let Value::Object(mut told) = read_json(faults).ok()? else { return None };
    let reviews = match told.get("reviews")? {
        Value::Array(reviews) => reviews
            .iter()
            .map(|faults| match faults.as_array() {
                Some(faults) => faults.iter().map(in_words).collect::<Option<Vec<_>>>().map(Some),
                None => Some(None),
            })
            .collect::<Option<Vec<_>>>()?,
        // Python walks the keys of an object and the letters of a text, and none of those is a list.
        Value::Object(map) => vec![None; map.len()],
        Value::String(words) => vec![None; words.chars().count()],
        Value::Null | Value::Bool(_) | Value::Number(_) => return None,
    };
    Some((told.remove("head").unwrap_or(Value::Null), reviews))
}

fn merged_commit(found: &Seen) -> Option<&str> {
    let sha = found.get("mergeCommit")?.get("oid")?.as_str()?;
    delivery_rules::is_sha(sha).unwrap_or(false).then_some(sha)
}

impl DevLoop {
    /// `_view`: nothing when GitHub does not say.
    async fn view(&self, task: &DevTask) -> Result<Seen, Stop> {
        let number = rules::issue(task.pr_number);
        let argv = [
            "gh",
            "pr",
            "view",
            &number,
            "-R",
            &self.places.repo,
            "--json",
            "state,headRefOid,headRefName,baseRefName,isCrossRepository,mergeCommit",
        ];
        let (code, out, _) = self.there(&argv, 60).await?;
        match serde_json::from_str(&out) {
            Ok(Value::Object(found)) if code == 0 => Ok(found),
            _ => Ok(Seen::new()),
        }
    }

    /// `_pr`: its state and its commit.
    async fn pr(&self, task: &DevTask) -> Result<(String, String), Stop> {
        let found = self.view(task).await?;
        Ok((said(&found, "state"), said(&found, "headRefOid")))
    }

    fn matches(&self, task: &DevTask, pr: &Seen) -> bool {
        let is = |key, want: &str| pr.get(key).and_then(Value::as_str) == Some(want);
        task.repo == self.places.repo
            && !task.branch.is_empty()
            && is("headRefName", &task.branch)
            && is("baseRefName", "main")
            && pr.get("isCrossRepository") == Some(&Value::Bool(false))
            && pr
                .get("headRefOid")
                .filter(|head| value::truthy(head))
                .and_then(Value::as_str)
                .is_some_and(|head| [&task.approval_head, &task.refreshed_head].into_iter().chain(&task.heads).any(|own| own == head))
    }

    /// What GitHub shows of the pull request: its state ("" when it says nothing) and its commit, which is "" unless it is one
    /// of those that stand for what he has agreed to. The only place that learns of a merge, and it is on record before anything
    /// else is done.
    async fn look(&self, task: &mut DevTask) -> Result<(String, String), Stop> {
        let pr = self.view(task).await?;
        let (state, head, ours) = (said(&pr, "state"), said(&pr, "headRefOid"), self.matches(task, &pr));
        let agreed = |task: &DevTask| {
            if task.refreshed_head.is_empty() { task.approval_head.clone() } else { task.refreshed_head.clone() }
        };
        if state == "MERGED" && ours {
            task.merge_seen = true;
            task.merge_error.clear();
            if head != agreed(task) {
                task.refreshed_head.clone_from(&head);
            }
            if let Some(sha) = merged_commit(&pr) {
                task.merged_sha = sha.to_owned();
                if task.stage == "failed" {
                    // it was unsure: in the same save it goes back to `approve`, which publishes it
                    task.stage = "applying".to_owned();
                    task.error.clear();
                    task.merge_since = Scalar::default();
                }
            }
            self.save(task, false).await?;
        }
        if task.merge_seen {
            return Ok(("MERGED".to_owned(), agreed(task)));
        }
        Ok((state, if ours { head } else { String::new() }))
    }

    /// What has come of the merge is not known yet. The watcher looks again, and after `UNSURE_S` he decides.
    async fn wait(&self, task: &mut DevTask) -> Result<(), Stop> {
        if task.merge_since.number() == 0.0 {
            task.merge_since = Scalar::Float(self.now());
            self.save(task, false).await?;
        }
        if self.now() >= task.merge_since.number() + UNSURE_S {
            self.fail(task, "적용됐는지 GitHub에서 확인하지 못했어요. 다시 시도할지 취소할지 정해 주세요.").await?;
        }
        Ok(())
    }

    /// Whether there is nothing to ask of GitHub now: it is merged, what came of the merge is not known, or this is not what
    /// he has agreed to.
    async fn rests(&self, task: &mut DevTask, state: &str, head: &str) -> Result<bool, Stop> {
        if state == "MERGED" && !head.is_empty() {
            if task.merged_sha.is_empty() {
                self.wait(task).await?; // GitHub names the commit a moment later
            }
            return Ok(true);
        }
        if !state.is_empty() && (state != "OPEN" || head.is_empty()) {
            task.merge_requested = false; // certain: nothing came of a request
            self.fail(task, if state == "CLOSED" { CLOSED_MEANWHILE } else { MOVED }).await?;
            return Ok(true);
        }
        if task.merge_requested {
            self.wait(task).await?; // an open one proves nothing: GitHub may show the merge late
        }
        Ok(task.merge_requested || state.is_empty())
    }

    async fn look_and_rest(&self, task: &mut DevTask) -> Result<bool, Stop> {
        let (state, head) = self.look(task).await?;
        self.rests(task, &state, &head).await
    }

    /// An unsure task is unsure no longer when GitHub shows for certain that nothing came of the request. (Of a merge `look`
    /// learns.)
    async fn learn(&self, task: &mut DevTask, state: &str, head: &str) -> Result<(), Stop> {
        if state.is_empty() || !head.is_empty() && state != "CLOSED" {
            return Ok(());
        }
        task.merge_requested = false;
        match state {
            "CLOSED" => {
                task.stage = "closed".to_owned();
                task.error.clear();
            }
            "MERGED" => {
                task.stage = "closed".to_owned();
                task.error = "그사이 다른 내용이 올라와 병합됐어요.".to_owned();
            }
            _ => task.error = MOVED.to_owned(),
        }
        self.save(task, true).await
    }

    /// The task as it stands, if it is still the unsure one that he was asked about. Read under the lock.
    async fn still_unsure(&self, shown: &DevTask) -> Result<Option<DevTask>, Stop> {
        let now = self.load(&shown.id).await?;
        // each request has its own `merge_since`
        Ok(now.filter(|now| {
            proposal(now) == proposal(shown)
                && now.merge_since.number() == shown.merge_since.number()
                && now.stage == "failed"
                && now.unsure()
        }))
    }

    /// He has it tried again though nobody knows what came of the last request. It is still only what he has agreed to that
    /// may be merged. `None` when it is not the unsure one he was asked about any more.
    ///
    /// # Errors
    /// What GitHub or git raises.
    pub async fn retry(&self, task: DevTask) -> Result<Option<DevTask>, Stop> {
        let _held = self.lock.enter().await;
        let Some(mut now) = self.still_unsure(&task).await? else { return Ok(None) };
        let (state, head) = self.look(&mut now).await?;
        if state == "OPEN" && !head.is_empty() {
            now.stage = "applying".to_owned();
            now.error.clear();
            now.merge_requested = false;
            now.merge_attempts = 0;
            now.merge_since = Scalar::default();
            self.save(&mut now, true).await?;
        } else {
            self.learn(&mut now, &state, &head).await?;
        }
        Ok(Some(now))
    }

    /// He gives it up though nobody knows whether it was merged. It is over only when GitHub shows it closed: one that was
    /// merged after all is published. `None` as in `retry`.
    ///
    /// # Errors
    /// What GitHub raises.
    pub async fn cancel(&self, task: DevTask) -> Result<Option<DevTask>, Stop> {
        let _held = self.lock.enter().await;
        let Some(mut now) = self.still_unsure(&task).await? else { return Ok(None) };
        let (mut state, mut head) = self.look(&mut now).await?;
        if state == "OPEN" && !head.is_empty() {
            let number = rules::issue(now.pr_number);
            let argv = ["gh", "pr", "close", &number, "-R", &self.places.repo, "--comment", "보스가 적용을 취소했어요."];
            self.there(&argv, 60).await?;
            (state, head) = self.look(&mut now).await?;
        }
        self.learn(&mut now, &state, &head).await?;
        Ok(Some(now))
    }

    /// A pull request that somebody else has merged or closed leaves the list.
    ///
    /// # Errors
    /// When the tasks cannot be written.
    pub async fn reconcile(&self, prs: Option<&HashMap<i64, Map<String, Value>>>) -> Result<(), Stop> {
        // App news stays terminal. The coordinator still collects a delayed roll or trial receipt without a phone.
        for task in self.all().await? {
            if task.stage == "released" && (task.rollout == "waiting" || task.trial == "pending" || task.cleanup == "pending") {
                self.release_status(task, true).await?;
            }
        }
        let Some(prs) = prs else { return Ok(()) };
        let _held = self.lock.enter().await;
        for mut task in self.all().await? {
            let gone = !task.pr_number.is_some_and(|pr| prs.contains_key(&pr));
            if task.stage == "failed" && task.unsure() && gone {
                let (state, head) = self.look(&mut task).await?;
                self.learn(&mut task, &state, &head).await?;
            } else if UNDECIDED.contains(&task.stage.as_str())
                && task.merged_sha.is_empty()
                && task.pr_number.is_some_and(|pr| pr != 0)
                && gone
                && matches!(self.pr(&task).await?.0.as_str(), "MERGED" | "CLOSED")
            {
                task.stage = "closed".to_owned();
                self.save(&mut task, true).await?;
            }
        }
        Ok(())
    }

    /// Brings main into its pull request without a model (`pr_refresh`): ("done", the new head), ("current", "") when main is
    /// in it already, or ("unfit", why) when that takes an implementer.
    ///
    /// # Errors
    /// What git writes that is no text, and what writing the task raises.
    pub async fn refresh(&self, task: &DevTask) -> Result<(String, String), Stop> {
        let mut task = task.clone();
        self.refresh_into(&mut task).await
    }

    /// `refresh`, which also moves `task` on as the Python does.
    async fn refresh_into(&self, task: &mut DevTask) -> Result<(String, String), Stop> {
        let agreed = |task: &DevTask| {
            let unmended = if task.mended { "" } else { &task.reviewed };
            [&task.refreshed_head, &task.approval_head].into_iter().find(|head| !head.is_empty()).map_or(unmended, |head| head).to_owned()
        };
        let expected = agreed(task);
        let answer = |outcome: &str, more: &str| Ok((outcome.to_owned(), more.to_owned()));
        if expected.is_empty() || task.branch.is_empty() || task.repo != self.places.repo {
            return answer("unfit", "확인한 PR 커밋이 없어요.");
        }
        let head = match pr_refresh::refresh(&self.places.checkout, &task.branch, Some(&expected)).await {
            Ok(Some(head)) => head,
            Ok(None) => return answer("current", ""),
            Err(pr_refresh::Refused::Unfit(why)) => {
                tracing::info!(target: TARGET, "#{} needs its implementer: {why}", rules::issue(task.issue_number));
                return answer("unfit", &why);
            }
            Err(pr_refresh::Refused::Broken(why)) => return Err(failed(why)),
        };
        let _held = self.lock.enter().await;
        let current = self.load(&task.id).await?.filter(|current| {
            let theirs = [&current.refreshed_head, &current.approval_head, &current.reviewed];
            let theirs = theirs.into_iter().find(|head| !head.is_empty()).map_or("", |head| head);
            current.stage == task.stage && current.round == task.round && theirs == expected
        });
        let Some(mut current) = current else { return answer("unfit", "그사이 PR이 달라졌어요.") };
        current.refreshed_head.clone_from(&head);
        current.heads.push(head.clone());
        task.refreshed_head.clone_from(&head);
        task.heads.clone_from(&current.heads);
        self.save(&mut current, false).await?;
        answer("done", &head)
    }

    /// Sends the implementer back to a pull request that cannot be applied: once for each state of main, and `MOST_REPAIRS`
    /// times in all. `None` when that has been tried, or when something has happened to the task since `task` was read.
    ///
    /// # Errors
    /// What launching raises.
    pub async fn repair(&self, task: &DevTask, why: &str) -> Result<Option<DevTask>, Stop> {
        self.git(&["fetch", "origin", "main"], 120).await?;
        let (code, out, _) = self.git(&["rev-parse", "origin/main"], 60).await?;
        let head = text::strip(&out);
        let _held = self.lock.enter().await;
        let now = self.load(&task.id).await?;
        let Some(mut now) = now.filter(|now| {
            code == 0
                && !head.is_empty()
                && now.stage == task.stage
                && (UNDECIDED.contains(&now.stage.as_str()) || now.stage == "applying")
                && !now.unsure()
                && now.repaired_on != head
                && now.repairs < MOST_REPAIRS
        }) else {
            return Ok(None);
        };
        if !self.over(&now).await? {
            return Ok(None);
        }
        now.repaired_on = head.to_owned();
        now.repairs = now.repairs.saturating_add(1);
        now.mended = false; // another state of the code: it is reviewed again, and no more often than it is repaired
        let why = format!("The pull request cannot be applied: {why}. Repair it.");
        self.resume_held(now, &why).await.map(Some)
    }

    /// The processes of the tabs named `label`, a list for each tab; `None` for a tab that Rex does not tell of.
    async fn tabs_named(&self, label: &str) -> Result<Vec<Option<Listed>>, Stop> {
        let mut told = Vec::new();
        for session in self.tabs().await?.unwrap_or_default() {
            if session.get("label").and_then(Value::as_str) == Some(label) {
                let id = session.get("session_id").map_or_else(|| "None".to_owned(), value::str);
                told.push(self.processes(&id).await?);
            }
        }
        Ok(told)
    }

    /// `_implementer_state`: true while the implementer runs, false when it has ended, `None` unknown.
    async fn implementer_runs(&self, task: &DevTask) -> Result<Option<bool>, Stop> {
        let tabs = self.tabs_named(&self.label(task)).await?;
        for process in tabs.iter().flatten().flatten() {
            for key in ["child", "foreground"] {
                match process.get(key).filter(|one| value::truthy(one)) {
                    Some(Value::Object(one)) if one.get("name") == Some(&"omp".into()) => return Ok(Some(true)),
                    Some(Value::Object(_)) | None => {}
                    // told in a form nobody knows: taken for ended, a second one would start in the same worktree
                    Some(_) => return Err(Stop::Failed(format!("rex tells {key} in another form").into())),
                }
            }
        }
        let over = |process: &Map<String, Value>| ["child", "last_exit"].iter().any(|key| process.get(*key).is_some_and(value::truthy));
        let settled = !tabs.is_empty() && tabs.iter().all(|tab| tab.as_ref().is_some_and(|tab| tab.iter().all(over)));
        Ok(settled.then_some(false))
    }

    /// Whether its next turn may begin: its tab is gone, or its implementer has ended there. Not while Rex does not say so: two
    /// of them must never work in one worktree.
    ///
    /// # Errors
    /// What running `rex` raises.
    pub async fn over(&self, task: &DevTask) -> Result<bool, Stop> {
        let Some(tabs) = self.tabs().await? else { return Ok(false) };
        let label = self.label(task);
        if tabs.iter().all(|session| session.get("label").and_then(Value::as_str) != Some(&label)) {
            return Ok(true);
        }
        Ok(self.implementer_runs(task).await? == Some(false))
    }

    /// One look at a task that is worked on.
    ///
    /// # Errors
    /// What git, GitHub or Rex raise.
    pub async fn poll(&self, task: DevTask) -> Result<DevTask, Stop> {
        let _held = self.lock.enter().await;
        let mut task = self.load(&task.id).await?.unwrap_or(task);
        match task.stage.as_str() {
            "queued" => return if self.held(&task).await? { Ok(task) } else { self.begin(task).await },
            "reviewing" => return self.heard(task).await,
            "implementing" if !task.worktree.is_empty() => {}
            _ => return Ok(task),
        }
        let result = Path::new(&task.worktree).join(".velody-result.json");
        if result.is_file() {
            if !self.over(&task).await? {
                return Ok(task); // it goes on as soon as this turn has ended: until then it may still push
            }
            let data = match read_json(&result) {
                Ok(data) => data,
                Err(wrong) => {
                    let why = format!("결과 파일을 읽지 못했어요: {}", caught(wrong)?);
                    return self.failed_with(task, &why).await;
                }
            };
            let Value::Object(data) = data else { return self.failed_with(task, "결과 파일 형식이 올바르지 않아요.").await };
            return self.turn_ended(task, &data).await;
        }
        if !self.over(&task).await? {
            return Ok(task);
        }
        if task.waiting.is_empty() && task.found.is_empty() {
            return self.failed_with(task, "구현 에이전트가 결과 파일 없이 종료했어요.").await;
        }
        in_turn(&mut task, rules::came_to_nothing);
        self.resume_held(task, "").await
    }

    /// What the implementer has written about its turn.
    async fn turn_ended(&self, mut task: DevTask, data: &Map<String, Value>) -> Result<DevTask, Stop> {
        let worded = |key| value::str_or(data.get(key), "");
        if !data.get("ok").is_some_and(value::truthy) {
            if !task.waiting.is_empty() || !task.found.is_empty() {
                in_turn(&mut task, rules::came_to_nothing);
                return self.resume_held(task, "").await;
            }
            let reason = ["error", "summary"].into_iter().map(worded).find(|said| !said.is_empty());
            let why = format!("구현에 실패했어요: {}", reason.as_deref().unwrap_or("구현에 실패했어요."));
            return self.failed_with(task, &why).await;
        }
        task.pr_url = worded("pr_url");
        task.pr_number = data.get("pr_number").and_then(rules::whole);
        task.summary = rules::clamp_summary(&worded("summary"));
        task.test_result = text::slice_chars(&worded("tests"), None, Some(400));
        task.error.clear();
        task.given.clear();
        in_turn(&mut task, |turn| rules::account(turn, data.get("left")));
        if !task.waiting.is_empty() || !task.found.is_empty() {
            return self.resume_held(task, "").await;
        }
        if task.pr_number.is_none_or(|pr| pr == 0) {
            return self.failed_with(task, "구현 에이전트가 PR 번호를 남기지 않았어요.").await;
        }
        if task.mended {
            let head = self.pr(&task).await?.1;
            if head.is_empty() {
                return Ok(task);
            }
            task.approval_head = head;
            return self.put_to_him(task, false).await;
        }
        self.review(task).await
    }

    /// The name of the tab that reviews it (`_review_label`).
    #[must_use]
    pub fn review_label(&self, task: &DevTask) -> String {
        format!("벨로디 검토 #{}", rules::issue(task.issue_number))
    }

    fn review_tree(&self, task: &DevTask) -> PathBuf {
        if task.review_folder.is_empty() {
            return self.places.wt_root.join(format!("review-{}", rules::issue(task.issue_number)));
        }
        self.places.wt_root.join(&task.review_folder)
    }

    async fn drop_review_tree(&self, task: &DevTask) -> Result<(), Stop> {
        // older records do not establish ownership of a disposable directory
        if !rules::is_review_folder(&task.review_folder, task.issue_number) {
            return Ok(());
        }
        let tree = self.review_tree(task);
        if tree.exists() && !tree.is_symlink() {
            let said = tree.to_string_lossy();
            if self.git(&["worktree", "remove", "--force", &said], 120).await?.0 == 0 {
                drop(fs::remove_dir_all(&tree)); // as `ignore_errors=True`
            }
        }
        Ok(())
    }

    /// Its implementer is done. Before he is asked, reviewers look for faults in it, in a worktree of their own and on exactly
    /// the commit that would be applied. What they write stays on this computer: the repository is public, and they read his
    /// words and the journal.
    async fn review(&self, mut task: DevTask) -> Result<DevTask, Stop> {
        let head = self.pr(&task).await?.1;
        if head.is_empty() {
            return Ok(task); // GitHub does not answer: the next look tries again
        }
        self.drop_review_tree(&task).await?;
        task.stage = "reviewing".to_owned();
        task.reviewed.clone_from(&head);
        task.unchecked = false;
        let prefix = format!("review-{}-", rules::issue(task.issue_number));
        match temp::folder(&self.places.wt_root, &prefix) {
            Ok(folder) => {
                task.review_folder = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            }
            Err(wrong) => {
                let why = os::error(&wrong, &self.places.wt_root);
                tracing::warn!(target: TARGET, "#{} could not create the review directory: {why}", rules::issue(task.issue_number));
                return self.put_to_him(task, true).await;
            }
        }
        self.save(&mut task, true).await?;
        let tree = self.review_tree(&task);
        let tree_said = tree.to_string_lossy().into_owned();
        self.git(&["fetch", "origin", &task.branch], 120).await?;
        let (mut code, mut out, mut err) = self.git(&["worktree", "add", "--detach", &tree_said, &head], 180).await?;
        if code == 0 {
            match self.ready_for_review(&task, &tree).await {
                Ok(()) => (code, out, err) = self.start_reviewers(&task, &tree, &head).await?,
                Err(wrong) if wrong.kind() == std::io::ErrorKind::InvalidData => return Err(failed(wrong.to_string())),
                Err(wrong) => (code, err) = (1, wrong.to_string()),
            }
        }
        if code != 0 {
            let why = rules::detail(code, &out, &err);
            tracing::warn!(target: TARGET, "#{} could not be reviewed: {why}", rules::issue(task.issue_number));
            return self.put_to_him(task, true).await;
        }
        Ok(task)
    }

    async fn ready_for_review(&self, task: &DevTask, tree: &Path) -> std::io::Result<()> {
        copy_native(&self.places.checkout, tree).await?;
        copy_native(Path::new(&task.worktree), tree).await?;
        let words: Vec<&str> = std::iter::once(task.request.as_str()).chain(task.said.iter().map(String::as_str)).collect();
        let [words_file, _] = REVIEW_FILES;
        let path = tree.join(words_file);
        fs::File::create(&path)
            .and_then(|mut file| file.write_all(words.join("\n").as_bytes()))
            .map_err(|wrong| std::io::Error::other(os::error(&wrong, &path)))?;
        self.exclude(task).await
    }

    async fn start_reviewers(&self, task: &DevTask, tree: &Path, head: &str) -> Result<(i64, String, String), Stop> {
        let [words, faults] = REVIEW_FILES.map(|name| tree.join(name).to_string_lossy().into_owned());
        let launcher = self.core.config.backend.with_file_name("tools").join("native/run.sh");
        let launcher = launcher.canonicalize().unwrap_or(launcher).to_string_lossy().into_owned();
        let tree = tree.to_string_lossy();
        let label = self.review_label(task);
        let argv = [
            "rex",
            "session",
            "new",
            &label,
            "--json",
            "--keep-open",
            "--cwd",
            &tree,
            "--",
            &launcher,
            "velody-work",
            "dev-review",
            &words,
            &tree,
            head,
            &faults,
        ];
        self.rex(&argv).await
    }

    /// Whether its review has ended, whether or not it has written anything. Not while Rex does not say so.
    async fn review_over(&self, task: &DevTask) -> Result<bool, Stop> {
        let Some(tabs) = self.tabs().await? else { return Ok(false) };
        let label = self.review_label(task);
        for session in tabs {
            if session.get("label").and_then(Value::as_str) != Some(&label) {
                continue;
            }
            let id = session.get("session_id").map_or_else(|| "None".to_owned(), value::str);
            if self.exited(&id).await? != Some(true) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// What the reviewers have found goes to its implementer, once. They pass nothing: whether the change is applied is his
    /// decision.
    async fn heard(&self, mut task: DevTask) -> Result<DevTask, Stop> {
        let over = self.review_over(&task).await?; // asked first: what they found is written before the program ends
        let [_, faults] = REVIEW_FILES;
        let Some((looked_at, reviews)) = read_reviews(&self.review_tree(&task).join(faults)) else {
            return if over { self.put_to_him(task, true).await } else { Ok(task) };
        };
        let head = self.pr(&task).await?.1;
        if head.is_empty() {
            return Ok(task);
        }
        if looked_at.as_str() != Some(&head) || head != task.reviewed {
            return Box::pin(self.review(task)).await; // somebody has pushed meanwhile
        }
        let unchecked = reviews.iter().all(Option::is_none);
        let found: Vec<String> = reviews.into_iter().flatten().flatten().collect();
        if found.is_empty() {
            return self.put_to_him(task, unchecked).await;
        }
        task.found = found;
        task.stage = "implementing".to_owned();
        task.mended = task.waiting.is_empty(); // with new words of his it is new work, which is looked at again
        self.save(&mut task, true).await?;
        self.drop_review_tree(&task).await?;
        self.resume_held(task, "").await
    }

    /// It waits for his decision, unless he has said more meanwhile.
    async fn put_to_him(&self, mut task: DevTask, unchecked: bool) -> Result<DevTask, Stop> {
        if !task.mended {
            task.approval_head.clone_from(&task.reviewed);
        }
        task.unchecked = unchecked;
        task.stage = if task.waiting.is_empty() { "awaiting_approval" } else { "implementing" }.to_owned();
        self.save(&mut task, true).await?;
        self.drop_review_tree(&task).await?;
        if task.waiting.is_empty() { Ok(task) } else { Box::pin(self.resume_held(task, "")).await }
    }

    /// `_ci_checks`: the checks of GitHub Actions, or why they cannot be read.
    async fn ci_checks(&self, task: &DevTask) -> Result<Result<Vec<Map<String, Value>>, String>, Stop> {
        let number = rules::issue(task.pr_number);
        let argv = ["gh", "pr", "checks", &number, "-R", &self.places.repo, "--json", "name,bucket,workflow"];
        let (code, out, err) = self.there(&argv, 60).await?;
        let Ok(Value::Array(checks)) = serde_json::from_str(if out.is_empty() { "[]" } else { &out }) else {
            return Ok(Err(rules::detail(code, &out, &err)));
        };
        // Only GitHub Actions check runs carry a workflow name; review bots and other status contexts have an empty one and
        // must not gate the merge.
        Ok(Ok(checks
            .into_iter()
            .filter_map(|check| if let Value::Object(check) = check { Some(check) } else { None })
            .filter(|check| !text::strip(&value::str_or(check.get("workflow"), "")).is_empty())
            .collect()))
    }

    /// Waits for every GitHub Actions check of the commit `head` to pass; returns why not, in Korean, or nothing. They take a
    /// moment to appear after a push: until then neither those of the commit before it nor none at all count. Checks that are
    /// waiting or at work are waited for however long that takes, as one runner has many before it (GitHub itself ends what has
    /// waited for a day); only its silence about them has a limit.
    async fn wait_for_ci(&self, task: &mut DevTask, head: &str) -> Result<Option<String>, Stop> {
        let mut deadline = self.now() + self.places.ci_timeout;
        loop {
            let (state, now) = self.look(task).await?;
            if state == "MERGED" {
                return Ok(now
                    .is_empty()
                    .then(|| "기다리는 동안 새로 올라온 내용이 있어서 적용하지 않았어요. 다시 보고 정해 주세요.".to_owned()));
            }
            if state == "CLOSED" {
                return Ok(Some(CLOSED_MEANWHILE.to_owned()));
            }
            let (checks, detail) = match if now == head { Some(self.ci_checks(task).await?) } else { None } {
                Some(Ok(checks)) => (checks, String::new()),
                Some(Err(detail)) => (Vec::new(), detail),
                None => (Vec::new(), String::new()),
            };
            let bucket = |check: &Map<String, Value>| text::lower(&value::str_or(check.get("bucket"), ""));
            if !checks.is_empty() {
                let red: Vec<String> = checks
                    .iter()
                    .filter(|check| matches!(bucket(check).as_str(), "fail" | "cancel"))
                    .map(|check| value::str_or(check.get("name"), "?"))
                    .collect();
                if !red.is_empty() {
                    return Ok(Some(format!("CI 검사가 실패했어요: {}", red.join(", "))));
                }
                if checks.iter().all(|check| matches!(bucket(check).as_str(), "pass" | "skipping")) {
                    return Ok(None);
                }
                deadline = self.now() + self.places.ci_timeout;
            } else if self.now() >= deadline && !state.is_empty() && now != head {
                return Ok(Some("기다리는 동안 새로 올라온 내용이 있어서 적용하지 않았어요. 다시 보고 정해 주세요.".to_owned()));
            } else if self.now() >= deadline {
                let minutes = (self.places.ci_timeout / 60.0).floor();
                let more = if detail.is_empty() { String::new() } else { format!(": {detail}") };
                return Ok(Some(format!("CI 검사가 어떻게 됐는지 GitHub에서 {minutes:.0}분 동안 알 수 없었어요{more}")));
            }
            self.core.clock.sleep(self.places.ci_poll_interval).await;
        }
    }

    async fn send_back(&self, task: &mut DevTask, why: &str) -> Result<(), Stop> {
        if Box::pin(self.repair(task, why)).await?.is_none() {
            self.fail(task, why).await?;
        }
        Ok(())
    }

    /// The decision follows only mechanical refreshes. GitHub, not the checkout, identifies the squash. Another request is made
    /// only after GitHub has refused the last one, or when he says so (`retry`).
    async fn merge(&self, task: &mut DevTask) -> Result<(), Stop> {
        let (mut why, mut fresh) = (String::new(), false);
        for _ in 0..MOST_MERGES {
            if !fresh {
                // after a final refresh it goes straight to the checks: GitHub may still show the previous commit
                let (state, head) = self.look(task).await?;
                if state.is_empty() && !task.unsure() {
                    return self.fail(task, "GitHub에서 PR의 상태를 읽지 못했어요.").await;
                }
                if self.rests(task, &state, &head).await? {
                    return Ok(());
                }
                let (outcome, told) = Box::pin(self.refresh_into(task)).await?;
                if outcome == "unfit" {
                    return self.send_back(task, &format!("main과 충돌해요: {told}")).await;
                }
                if !why.is_empty() && outcome == "current" {
                    return self.send_back(task, &why).await;
                }
            }
            let wanted = if task.refreshed_head.is_empty() { task.approval_head.clone() } else { task.refreshed_head.clone() };
            if let Some(red) = self.wait_for_ci(task, &wanted).await? {
                if red.starts_with("CI 검사가 실패했어요") {
                    return self.send_back(task, &red).await;
                }
                return self.fail(task, &red).await;
            }
            if self.look_and_rest(task).await? {
                return Ok(());
            }
            // The checks may have stood in line for hours. Do not take a stale number if main moved meanwhile.
            let (status, detail) = Box::pin(self.refresh_into(task)).await?;
            if status == "unfit" {
                return self.send_back(task, &format!("main과 충돌해요: {detail}")).await;
            }
            if status == "done" {
                (why, fresh) = (String::new(), true);
                continue;
            }
            if task.merge_attempts >= MOST_MERGES {
                let why = task.merge_error.clone();
                return self.fail(task, &why).await;
            }
            task.merge_requested = true;
            task.merge_since = Scalar::Float(self.now());
            task.merge_error = "병합 요청의 결과를 확인하지 못했어요.".to_owned();
            task.merge_attempts = task.merge_attempts.saturating_add(1);
            self.save(task, false).await?;
            let number = rules::issue(task.pr_number);
            let argv = ["gh", "pr", "merge", &number, "--squash", "-R", &self.places.repo, "--match-head-commit", &wanted];
            let (code, out, err) = self.there(&argv, 180).await?;
            task.merge_error =
                if code == 0 { String::new() } else { format!("PR을 병합하지 못했어요: {}", rules::detail(code, &out, &err)) };
            if code != 0 && rules::refused(&out, &err).map_err(|wrong| failed(format!("{wrong:?}")))? {
                task.merge_requested = false;
            }
            self.save(task, false).await?;
            if self.look_and_rest(task).await? {
                return Ok(());
            }
            (why, fresh) = (task.merge_error.clone(), false);
        }
        let why = if why.is_empty() { "검사 중 main이 계속 바뀌어 새 검사가 필요해요." } else { &why };
        self.fail(task, why).await
    }

    /// The part of `approve` that records the decision, durable even while another publisher holds the long-running publication
    /// lock. `Err` with the task: there is nothing more to do with it.
    async fn decide(&self, offered: DevTask, closes: Option<IndexMap<String, Vec<Value>>>) -> Result<Result<DevTask, DevTask>, Stop> {
        let _held = self.lock.enter().await;
        let _decision = self.decision_lock().await?;
        let Some(mut task) = self.load(&offered.id).await? else { return Ok(Err(offered)) };
        if task.stage == "awaiting_approval" {
            if proposal(&offered) != proposal(&task) {
                return Ok(Err(task)); // a button for an earlier turn
            }
            if task.pr_number.is_none_or(|pr| pr == 0) {
                return Ok(Err(self.failed_with(task, "병합할 PR 번호가 없어요.").await?));
            }
            task.stage = "applying".to_owned();
            task.closes = closes.unwrap_or_default();
            task.approved_at = Scalar::Float(self.now());
            task.merge_attempts = 0;
            task.merge_error.clear();
            task.merge_since = Scalar::default();
            self.save(&mut task, true).await?;
        } else if task.stage != "applying" {
            return Ok(Err(task));
        }
        Ok(Ok(task))
    }

    /// He has agreed to it. `closes`: the twins that his question named, which are closed with it unless they have changed
    /// since. A task that is found in the stage "applying" was agreed to before this gateway was restarted, and goes on.
    ///
    /// # Errors
    /// What git or GitHub raise.
    pub async fn approve(&self, task: DevTask, closes: Option<IndexMap<String, Vec<Value>>>) -> Result<DevTask, Stop> {
        let mut task = match self.decide(task, closes).await? {
            Ok(task) => task,
            Err(task) => return Ok(task),
        };
        match Box::pin(self.publish_approved(&mut task)).await {
            Ok(None) => {}
            Ok(Some(done)) => return Ok(done),
            Err(stop) => {
                let why = format!("발행하지 못했어요: {}", caught(stop)?);
                return self.failed_with(task, &why).await;
            }
        }
        for (twin_id, shown) in task.closes.clone() {
            let twin = self.load(&twin_id).await?;
            // one that has changed since is his to decide
            if let Some(twin) = twin.filter(|twin| UNDECIDED.contains(&twin.stage.as_str()) && proposal(twin) == shown) {
                let why = format!("같은 일을 한 #{} 를 적용했어요", rules::issue(task.issue_number));
                self.reject(twin, &why).await?;
            }
        }
        self.release_status(task, false).await // the roll may begin before the app build
    }

    /// The course of `approve` under the publication turn. `Some`: the answer, nothing after it is done. Its errors are the
    /// ones that `approve` catches as "not published", or raises.
    async fn publish_approved(&self, task: &mut DevTask) -> Result<Option<DevTask>, Stop> {
        let _turn = match self.publish_turn().await {
            Ok(turn) => turn,
            // another publisher; the watcher resumes this decision
            Err(Undelivered::Pending(_)) => return Ok(Some(self.load(&task.id).await?.unwrap_or_else(|| task.clone()))),
            Err(Undelivered::Held(why)) => return Err(failed(why)),
            Err(Undelivered::Stop(stop)) => return Err(stop),
        };
        let current = self.load(&task.id).await?;
        let Some(current) = current.filter(|current| current.stage == "applying") else {
            return Ok(Some(self.load(&task.id).await?.unwrap_or_else(|| task.clone())));
        };
        if !self.book().await.map_err(undelivered)?.blocked(&task.id).is_empty() {
            return Ok(Some(current));
        }
        *task = current;
        if task.approved_at.number() == 0.0 {
            task.approved_at = Scalar::Float(task.updated_ts);
        }
        if task.approval_head.is_empty() && !task.mended {
            task.approval_head.clone_from(&task.reviewed); // a decision made by an earlier gateway
        }
        if task.approval_head.is_empty() || task.repo != self.places.repo {
            self.fail(task, "승인한 PR 커밋을 확인하지 못했어요.").await?;
            return Ok(Some(task.clone()));
        }
        if task.merged_sha.is_empty() {
            self.merge(task).await?;
        }
        if task.merged_sha.is_empty() {
            return Ok(Some(self.load(&task.id).await?.unwrap_or_else(|| task.clone())));
        }
        // Retry on the next watch, then at most once a minute. Even after the push limit a late tag can settle the reservation.
        if task.publish_failures > 1 && self.now() < task.updated_ts + 60.0 {
            return Ok(Some(task.clone()));
        }
        match self.publish(task).await {
            Ok(()) => {}
            Err(Undelivered::Pending(why)) => {
                task.publish_failures = task.publish_failures.saturating_add(1);
                let said = format!("병합은 끝났지만 태그 발행을 확인하지 못했어요({}회). 다시 확인할게요: {why}", task.publish_failures);
                task.error = text::slice_chars(&said, None, Some(400));
                tracing::warn!(
                    target: TARGET,
                    "#{} publication pending at {}: {why}",
                    rules::issue(task.issue_number),
                    task.merged_sha
                );
                self.save(task, true).await?;
                return Ok(Some(task.clone()));
            }
            Err(wrong) => return Err(undelivered(wrong)),
        }
        task.stage = "merged".to_owned();
        task.error.clear();
        task.rollout = "waiting".to_owned();
        self.save(task, true).await?;
        Ok(None)
    }

    /// Where its release stands: app publication, rollout, a requested trial and cleanup are independent outcomes; `check_app`:
    /// GitHub is asked about the app.
    ///
    /// # Errors
    /// What GitHub raises that the Python does not catch.
    pub async fn release_status(&self, task: DevTask, check_app: bool) -> Result<DevTask, Stop> {
        let mut task = task;
        if let Err(wrong) = Box::pin(self.released(&mut task, check_app)).await {
            let why = match wrong {
                Undelivered::Held(why) | Undelivered::Pending(why) => why,
                Undelivered::Stop(stop) => caught(stop)?,
            };
            tracing::info!(target: TARGET, "#{} publication waiting: {why}", rules::issue(task.issue_number));
        }
        Ok(task)
    }

    async fn released(&self, task: &mut DevTask, check_app: bool) -> Result<(), Undelivered> {
        let _turn = self.publish_turn().await?;
        let Some(saved) = self.load(&task.id).await? else { return Ok(()) };
        *task = saved;
        if !matches!(task.stage.as_str(), "merged" | "released") || task.repo != self.places.repo || task.version.is_empty() {
            return Ok(());
        }
        if task.merged_sha.is_empty() {
            // pre-upgrade merged task: never deploy a second time
            if task.reviewed.is_empty() || task.mended {
                return Ok(());
            }
            task.approval_head.clone_from(&task.reviewed);
            let pr = self.view(task).await?;
            let Some(sha) = merged_commit(&pr).filter(|_| said(&pr, "state") == "MERGED" && self.matches(task, &pr)) else {
                return Ok(());
            };
            task.merged_sha = sha.to_owned();
            task.tag = format!("v{}", task.version);
            task.rollout = "waiting".to_owned();
            task.roll_started = true;
            task.approved_at = Scalar::Float(task.updated_ts);
            self.save(task, false).await?;
        }
        let shaped = delivery_rules::is_tag(&task.tag).and_then(|tag| Ok(tag && delivery_rules::is_sha(&task.merged_sha)?));
        if !shaped.map_err(|wrong| Undelivered::Held(format!("{wrong:?}")))? {
            return Ok(());
        }
        let before = (task.rollout.clone(), task.roll_started, task.roll_evidence.clone(), task.trial.clone());
        if let Err(wrong) = self.rollout(task).await {
            let why = match wrong {
                Undelivered::Held(why) | Undelivered::Pending(why) => why,
                Undelivered::Stop(stop) => caught(stop)?,
            };
            tracing::info!(target: TARGET, "#{} rollout not yet verified: {why}", rules::issue(task.issue_number));
        }
        if task.trial == "pending" {
            let records = self.publications().await?;
            if let Some(item) = records.get(&task.tag).filter(|item| item.get("sha").and_then(Value::as_str) == Some(&task.merged_sha)) {
                task.trial = value::str(item.get("trial").unwrap_or(&Value::Null));
                task.trial_evidence = item.get("trial_evidence").map(value::str).unwrap_or_default();
            }
        }
        if before != (task.rollout.clone(), task.roll_started, task.roll_evidence.clone(), task.trial.clone()) {
            self.save(task, false).await?;
        }
        let previous = task.stage.clone();
        if check_app && previous == "merged" {
            self.app(task).await?;
        }
        if task.stage != previous {
            self.save(task, true).await?; // the app stays released even if cleanup is interrupted
        }
        if task.stage == "released" && task.cleanup == "pending" {
            self.cleanup_released(task).await?;
        }
        Ok(())
    }

    async fn cleanup_released(&self, task: &mut DevTask) -> Result<(), Stop> {
        if let Some(number) = task.issue_number.filter(|number| *number != 0 && !task.issue_closed) {
            let number = number.to_string();
            let (code, _, _) = self.there(&["gh", "issue", "close", &number, "-R", &self.places.repo], 60).await?;
            task.issue_closed = code == 0;
        }
        if let Err(wrong) = self.cleanup(task).await {
            let why = match wrong {
                Undelivered::Held(why) | Undelivered::Pending(why) => why,
                Undelivered::Stop(stop) => caught(stop)?,
            };
            task.cleanup = "held".to_owned();
            task.cleanup_reason = text::slice_chars(&why, None, Some(240));
        }
        self.save(task, false).await
    }

    /// He sends back what `task` was when he was shown it. `None` when it has been revised, given more to do or closed since:
    /// that stays as it is.
    ///
    /// # Errors
    /// What GitHub raises.
    pub async fn reject(&self, task: DevTask, reason: &str) -> Result<Option<DevTask>, Stop> {
        let _held = self.lock.enter().await;
        let shown = proposal(&task);
        let mut task = self.load(&task.id).await?.unwrap_or(task);
        if task.stage == "closed" || shown != proposal(&task) {
            return Ok(None);
        }
        if ["applying", "merged", "released"].contains(&task.stage.as_str()) || !task.merged_sha.is_empty() || task.unsure() {
            return Ok(Some(task));
        }
        let why = format!("보스가 반려했어요: {reason}");
        if let Some(number) = task.pr_number.filter(|pr| *pr != 0) {
            let number = number.to_string();
            let argv = ["gh", "pr", "close", &number, "-R", &self.places.repo, "--comment", &why];
            let (code, out, err) = self.there(&argv, 60).await?;
            if code != 0 {
                let why = format!("PR을 닫지 못했어요: {}", rules::detail(code, &out, &err));
                return self.failed_with(task, &why).await.map(Some);
            }
        }
        task.stage = "closed".to_owned();
        task.error = text::slice_chars(&why, None, Some(400));
        self.save(&mut task, true).await?;
        Ok(Some(task))
    }
}

/// What `approve` sees of a publication that cannot be done: its catch takes `Held`.
fn undelivered(wrong: Undelivered) -> Stop {
    match wrong {
        Undelivered::Held(why) | Undelivered::Pending(why) => failed(why),
        Undelivered::Stop(stop) => stop,
    }
}
