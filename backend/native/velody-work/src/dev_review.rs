//! Before the boss is asked whether to apply a change of the app, reviewers who did not write it
//! look for faults in it. `velody-work dev-review WORDS TREE HEAD OUT`, started by the dev loop in a tab of its own, in a
//! worktree that holds exactly the commit to be reviewed; it reads OUT. What a reviewer is given and what counts as a
//! finding is `velody_logic::dev_review`; here it is started, waited for and read.

use futures_util::stream::{FuturesUnordered, StreamExt as _};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;
use tokio::time::{Instant, timeout_at};
use velody_logic::dev_review::{self as rules, Fault};
use velody_logic::py::{num, os, text};
use velody_logic::sys;
use velody_out::model_choice::{BASE_URL, Models};
use velody_out::run::{CollectSpec, CommandSpec, EnvSpec, GroupSpec, OutError, StderrSpec, StdoutSpec, StopPolicy, run_group};
use velody_out::temp;

use crate::say;

const REVIEWERS: usize = 2;
const PATIENCE: Duration = Duration::from_secs(25 * 60);
const LOOK: Duration = Duration::from_millis(200);
/// From SIGTERM to SIGKILL for one that did not come to its end.
const GRACE: Duration = Duration::from_secs(5);

/// Only a model on this computer is shown the journal: private words stand there.
const JOURNAL: &str = r#"The logs of the last days show the times he met it: `journalctl --user -u velody-gateway --since "-3 days" --no-pager`. What was said and what
   went wrong there are your first cases."#;
const NO_JOURNAL: &str = "Read no journal and no log, and nothing under ~/.local, ~/.config or ~/.omp: private words stand there, and you do not run on his computer.";

fn brief(words: &str, folder: &str, out: &str, local: bool) -> String {
    let journal = if local { JOURNAL } else { NO_JOURNAL };
    format!(
        r#"You did not write the change in this worktree. Look for faults in it that the boss would meet. You decide nothing: nobody asks you whether it is good.

What he has said to Velody, his assistant, about it, in his own words, oldest first:
{words}

Work in this order.
1. Before you look at the change: write down what he meets today that he wants gone, or does not get and wants to have, as something that can be observed. Take it from his words
   and not from anybody's explanation of them. {journal}
2. Find in the code the whole path that leads there, from the place where it reaches him back to its cause, with every other way into the same thing.
3. Now read the change: `git diff $(git merge-base origin/main HEAD) HEAD`. Its commit messages, its change log and its tests say what its author believes; they prove nothing.
4. Look for faults of these kinds, each with a probe under {folder} that goes through the real path with the fakes the tests in `backend/tests` use:
   - What he asked for does not happen, for his own sentence or for others that he would mean the same way: change what it is about as well as how it is said, take it back ("하지 마"),
     let the outside world be slow or refuse.
   - Something that needed his yes before is done without it now, or on words that are no order.
   - Something private gets out, or he is told something that is not true.
   - Something that worked before is broken.
5. Run each probe on this commit and on the one before the change (`mkdir {folder}/before && git archive $(git merge-base origin/main HEAD) | tar -x -C {folder}/before`).
   Copy `backend/.native` from the review tree into the baseline if present. If either revision still needs its Rust module, run `PATH="$HOME/.cargo/bin:$PATH" CARGO_NET_OFFLINE=true tools/native/build.sh`
   inside its archive under {folder} (extract HEAD separately if needed); do not build in the review worktree. Report a blocked probe if the local toolchain or cached crates are missing.

A fault counts only when your probe has SHOWN it on this commit. Leave out: style, wishes, missing tests, what was the same before the change unless it is the very thing he asked for,
and what a test older than the change holds on purpose. To find none is a good answer.

Change no file in this worktree. No push, no gh, no web, no other branches, no GitHub issues, nothing on running services or on ports 8100 to 8200, no `rex` command, no writing to
~/.local or ~/.config, no `adb` and nothing on any phone. No whole test suite and no gradle: single test files at most.
Write {out}, at the very end and in one go: a JSON list of at most {most} objects, worst first, or [] when you have found none.
[{{"fault": "what he would meet, in one or two sentences", "shown": "the command and what came out, short", "where": "path:line"}}]
"#,
        most = rules::MOST_FAULTS,
    )
}

#[cfg(not(feature = "test-hooks"))]
fn patience() -> Duration {
    PATIENCE
}

#[cfg(feature = "test-hooks")]
fn patience() -> Duration {
    let said = sys::env_var("VELODY_WORK_PATIENCE_S").ok().and_then(|said| said.parse().ok());
    said.and_then(|said| Duration::try_from_secs_f64(said).ok()).unwrap_or(PATIENCE)
}

pub(crate) async fn main(args: &[OsString]) -> ExitCode {
    let [words, tree, head, out, ..] = args else {
        sys::report(format_args!("velody-work dev-review WORDS TREE HEAD OUT"));
        return ExitCode::FAILURE;
    };
    let Some(head) = head.to_str() else {
        sys::report(format_args!("dev-review: HEAD is no commit"));
        return ExitCode::FAILURE;
    };
    match review(Path::new(words), Path::new(tree), head, Path::new(out), patience()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            sys::report(format_args!("dev-review: {why}"));
            ExitCode::FAILURE
        }
    }
}

fn failed(path: &Path) -> impl FnOnce(io::Error) -> String + '_ {
    move |wrong| os::error(&wrong, path)
}

/// `Path.read_text(encoding="utf-8")`.
fn read_text(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(failed(path))?;
    String::from_utf8(bytes).map(os::newlines).map_err(|wrong| os::not_utf8(wrong.as_bytes()))
}

fn write(path: &Path, content: &str) -> Result<(), String> {
    fs::File::create(path).and_then(|mut file| file.write_all(content.as_bytes())).map_err(failed(path))
}

/// What the reviewer that writes `file` has found; `None` when it has not come to its end or nobody can read it.
fn found(file: &Path) -> Option<Vec<Fault>> {
    read_text(file).ok().and_then(|written| rules::faults(&written))
}

/// One reviewer: `omp` in the tree, in a group of its own that is ended whole when its patience is over. Nothing in its
/// environment can publish anything; `none` is a folder in which `gh` finds no account.
fn reviewer(model: &str, tree: &Path, none: &str, brief: &Path, patience: Duration) -> GroupSpec {
    let at = format!("@{}", brief.to_string_lossy());
    let argv = ["omp", "-p", "--no-title", "--auto-approve", "--model", model, "--thinking", "high", &at];
    let set: BTreeMap<OsString, OsString> = rules::shut_in([], none).into_iter().map(|(key, value)| (key.into(), value.into())).collect();
    let command = CommandSpec {
        argv: argv.iter().map(OsString::from).collect(),
        env: EnvSpec::Overlay { set, unset: rules::KEYS.iter().map(OsString::from).collect() },
        cwd: Some(tree.to_path_buf()),
        nice: None,
        program_label: Some("omp"),
    };
    let collect =
        CollectSpec { command, stdout: StdoutSpec::Null, stderr: StderrSpec::Null, timeout: Some(patience), ..CollectSpec::default() };
    GroupSpec { collect, stop: StopPolicy::TermThenKill { grace: GRACE }, ..GroupSpec::default() }
}

async fn review(words: &Path, tree: &Path, head: &str, out: &Path, patience: Duration) -> Result<(), String> {
    let said: Vec<String> =
        text::splitlines(&read_text(words)?).iter().filter(|line| !text::strip(line).is_empty()).map(|line| format!("- {line}")).collect();
    let said = said.join("\n");
    let choice = sys::home_dir().join(".config/velody/models.json");
    let chosen = Models::new(BASE_URL, choice).chosen("review").map_err(|wrong| wrong.to_string())?;
    let model = format!("opencodex/{chosen}");
    let short: String = head.chars().take(9).collect();
    say(format_args!("벨로디 검토: {short}, 검토자 {REVIEWERS}명 ({model})")).map_err(|wrong| wrong.to_string())?;

    let parent = std::env::temp_dir();
    let folder = temp::Scoped::new(&parent, "velody-review-").map_err(failed(&parent))?;
    let none = folder.path().join("none");
    fs::create_dir(&none).map_err(failed(&none))?;
    let local = model.starts_with("opencodex/local/");
    let mut files: Vec<PathBuf> = Vec::with_capacity(REVIEWERS);
    let mut specs = Vec::with_capacity(REVIEWERS);
    for n in 1..=REVIEWERS {
        let own = folder.path().join(format!("reviewer-{n}"));
        fs::create_dir(&own).map_err(failed(&own))?;
        let file = own.join("faults.json");
        let task = own.join("brief.md");
        write(&task, &brief(&said, &own.to_string_lossy(), &file.to_string_lossy(), local))?;
        specs.push((n, reviewer(&model, tree, &none.to_string_lossy(), &task, patience)));
        files.push(file);
    }

    let reviews = collect(specs, &files).await?;
    drop(folder);

    let reviews: Value = serde_json::to_value(reviews).map_err(|wrong| wrong.to_string())?;
    let told = num::json_dumps(&json!({"head": head, "reviews": reviews}), false, false, false);
    let mut part = out.file_name().ok_or("OUT names no file")?.to_owned();
    part.push(".part");
    let part = out.with_file_name(part);
    write(&part, &told)?;
    sys::rename_file(&part, out).map_err(failed(&part))
}

async fn collect(specs: Vec<(usize, GroupSpec)>, files: &[PathBuf]) -> Result<Vec<Option<Vec<Fault>>>, String> {
    let began = Instant::now();
    let mut running: FuturesUnordered<_> = specs.into_iter().map(|(n, spec)| async move { (n, run_group(&spec).await) }).collect();
    let mut late = Vec::new();
    let mut look = began;
    while !running.is_empty() {
        // Python checks every fifth of a second in reviewer order.
        look = look.checked_add(LOOK).ok_or("review clock overflow")?;
        let mut ended = Vec::new();
        while let Ok(Some(done)) = timeout_at(look, running.next()).await {
            ended.push(done);
        }
        ended.sort_by_key(|(n, _)| *n);
        for (n, done) in ended {
            match done {
                Ok(_) => {
                    let file = files.get(n.saturating_sub(1)).ok_or("a reviewer without a file")?;
                    let told = found(file).map_or_else(|| "끝내지 못함".to_owned(), |faults| format!("지적 {}개", faults.len()));
                    let took = num::fixed(began.elapsed().as_secs_f64(), 0);
                    say(format_args!("검토자 {n}: {told} ({took}초)")).map_err(|wrong| wrong.to_string())?;
                }
                Err(wrong) if matches!(wrong.kind(), OutError::Timeout { .. }) => late.push(n),
                Err(wrong) => return Err(wrong.to_string()),
            }
        }
    }
    late.sort_unstable();
    for n in late {
        // it had not come to its end
        if let Some(file) = files.get(n.saturating_sub(1))
            && let Err(wrong) = fs::remove_file(file)
            && wrong.kind() != io::ErrorKind::NotFound
        {
            return Err(os::error(&wrong, file));
        }
        say(format_args!("검토자 {n}: 시간 안에 끝나지 않음")).map_err(|wrong| wrong.to_string())?;
    }
    Ok(files.iter().map(|file| found(file)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_stalled_reviewer_loses_even_a_complete_looking_answer() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|why| why.to_string())?;
        let tree = dir.path();
        let files = [tree.join("late"), tree.join("done")];
        let mut specs = Vec::new();
        for (n, command) in [(1, "echo '[]' >late; echo ready >started; exec /bin/sleep 30"), (2, "echo '[]' >done")] {
            let mut spec = reviewer("local/test", tree, "none", tree, Duration::from_secs(2));
            spec.collect.command.argv = ["/bin/sh", "-c", command].map(OsString::from).into();
            specs.push((n, spec));
        }
        let reviews = tokio::time::timeout(Duration::from_secs(10), collect(specs, &files)).await.map_err(|why| why.to_string())??;
        assert!(tree.join("started").exists() && !tree.join("late").exists());
        assert_eq!(serde_json::to_value(reviews).map_err(|why| why.to_string())?, json!([null, []]));
        Ok(())
    }
}
