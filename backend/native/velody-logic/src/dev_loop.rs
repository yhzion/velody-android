//! What the development loop words and judges, from `backend/dev_loop.py`: names, the briefs handed to an implementer, what
//! its turn leaves behind and what a pull request is worth. The runner, the files and GitHub are the caller's.

use crate::py::{
    num,
    raised::{Result, re},
    re::{Flags, Re, ReError},
    text, value,
};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::LazyLock;

const BRIEF: &str = include_str!("dev_loop/brief.txt");
const FOLLOWUP: &str = include_str!("dev_loop/followup.txt");
const FAULTS: &str = include_str!("dev_loop/faults.txt");
const MENDED: &str = "There is no second review: the boss is asked next, and is told what you have left.";
const LEFT: &str = "\n   Add \"left\": a list with one short Korean sentence for the boss for each fault above that you have NOT mended: what it is and why you have left it. [] when you have mended all of them.";

/// GitHub has answered: nothing was merged (`REFUSED`), in what `gh pr merge` wrote.
pub fn refused(out: &str, err: &str) -> Result<bool> {
    static REFUSED: LazyLock<std::result::Result<Re, ReError>> = LazyLock::new(|| {
        Re::new(
            r"not mergeable|merge conflict|cannot be cleanly created|branch was modified|head changed|required status|protected branch|review is required|is (?:still )?a draft|draft state|not (?:allowed|authorized|permitted)|resource not accessible",
            Flags::IGNORECASE,
        )
    });
    Ok(REFUSED.as_ref().map_err(Clone::clone)?.search(&format!("{out}\n{err}"))?.is_some())
}

/// The number of the issue that `gh issue create` names, as its digits; `None` when it names none.
pub fn issue_in(out: &str) -> Result<Option<i128>> {
    let found = re!(r"/issues/(\d+)").search(out)?.and_then(|found| found.group(1));
    Ok(found.and_then(|digits| num::int_of(digits).ok()))
}

/// Whether `name` is a review folder this task has made (`review-7-abc_1`).
pub fn is_review_folder(name: &str, issue_number: Option<i64>) -> bool {
    let Some(rest) = name.strip_prefix(&format!("review-{}-", issue(issue_number))) else { return false };
    !rest.is_empty() && rest.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'))
}

/// What the two briefs read of a `DevTask`.
#[derive(Deserialize)]
pub struct Task {
    pub request: String,
    pub repo: String,
    pub issue_number: Option<i64>,
    pub branch: String,
    pub worktree: String,
    pub pr_number: Option<i64>,
    /// What he has added since the running turn began.
    pub waiting: Vec<String>,
    /// Faults that the reviewers have named and its implementer has not been given yet.
    pub found: Vec<String>,
    /// Its implementer has been given the faults of a review: he is asked next, without another review.
    pub mended: bool,
}

/// What a `DevTask` keeps of the turn that runs.
#[derive(Default, Deserialize)]
pub struct Turn {
    pub waiting: Vec<String>,
    /// What the running turn was given of what he added: it waits again when that turn comes to nothing.
    pub given: Vec<String>,
    pub found: Vec<String>,
    /// The faults that the running turn was given: they wait again when it comes to nothing.
    pub handed: Vec<String>,
    /// Faults that its implementer has not mended, and why.
    pub left: Vec<String>,
    /// It has not said which it has mended.
    pub unaccounted: bool,
}

/// What the rules read of a pull request as `gh` writes it.
#[derive(Deserialize)]
pub struct PullRequest {
    #[serde(default, rename = "isCrossRepository")]
    pub cross_repository: Value,
    #[serde(default)]
    pub mergeable: Value,
    #[serde(default)]
    pub files: Option<Vec<Map<String, Value>>>,
    #[serde(default, rename = "statusCheckRollup")]
    pub checks: Option<Vec<Map<String, Value>>>,
}

/// `int(value)` of a value of JSON; `None` where Python raises `TypeError` or `ValueError`, and for what no `i64` holds.
#[must_use]
pub fn whole(value: &Value) -> Option<i64> {
    let number = match value {
        Value::String(said) => num::int_of(said).ok()?,
        Value::Number(n) if n.is_f64() => num::round(n.as_f64()?.trunc()).ok()?,
        other => value::int(other)?,
    };
    i64::try_from(number).ok()
}

/// A file-safe name from a wish, at most 32 letters.
#[must_use]
pub fn slug(wish: &str) -> String {
    let lower = text::lower(wish);
    let words: Vec<&str> = lower.split(|c: char| !matches!(c, 'a'..='z' | '0'..='9')).filter(|word| !word.is_empty()).collect();
    let mut slug = words.join("-");
    slug.truncate(32);
    let slug = text::strip_of(&slug, "-");
    if slug.is_empty() { "task".to_owned() } else { slug.to_owned() }
}

/// The last line of a failed command's error, or of its output.
#[must_use]
pub fn detail(code: i64, out: &str, err: &str) -> String {
    let said = if err.is_empty() { out } else { err };
    let line = text::splitlines(text::strip(said)).pop().unwrap_or_else(|| format!("exit {code}"));
    text::slice_chars(&line, None, Some(240))
}

/// One line, the way a summary is written.
#[must_use]
pub fn clamp_summary(summary: &str) -> String {
    text::slice_chars(&text::split(summary).join(" "), None, Some(200))
}

/// `template` with its named places filled in one pass: what is put in is not looked at again, for a wish may hold such a name.
fn filled(template: &str, places: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let (put, after) = places
            .iter()
            .find_map(|(place, put)| Some((*put, from.strip_prefix(place)?)))
            .unwrap_or_else(|| ("{", from.get(1..).unwrap_or_default()));
        out.push_str(put);
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The number as the Python writes it into a name.
#[must_use]
pub fn issue(number: Option<i64>) -> String {
    number.map_or_else(|| "None".to_owned(), |number| number.to_string())
}

/// What he has added by voice, a line each.
fn added(by: &str, waiting: &[String]) -> String {
    waiting.iter().map(|words| format!("\n{by} added by voice: \"{words}\"")).collect()
}

/// The first turn's brief.
#[must_use]
pub fn build_brief(task: &Task, title: &str, open_prs: &str) -> String {
    let others = if open_prs.is_empty() {
        String::new()
    } else {
        format!("\nPull requests that are open now, with the files they change. Keep away from their lines where you can:\n{open_prs}\n")
    };
    filled(
        BRIEF,
        &[
            ("{issue}", &issue(task.issue_number)),
            ("{repo}", &task.repo),
            ("{request}", &task.request),
            ("{added}", &added("He", &task.waiting)),
            ("{title}", title),
            ("{worktree}", &task.worktree),
            ("{branch}", &task.branch),
            ("{others}", &others),
        ],
    )
}

/// The next turn of the same conversation: what he has added, or why the pull request cannot be applied as it is.
#[must_use]
pub fn build_followup(task: &Task, reason: &str) -> String {
    let (mut reason, mut left) = (reason.to_owned(), "");
    if !task.found.is_empty() {
        let second = if task.mended { MENDED } else { "" };
        reason.push_str(&filled(FAULTS, &[("{found}", &task.found.join("\n\n---\n\n")), ("{second}", second)]));
        left = LEFT;
    }
    let pr = match task.pr_number {
        Some(number) if number != 0 => format!("Pull request #{number} is open for this branch: update it, do not open another."),
        _ => format!("If no pull request is open for `{}`, open one with `gh pr create --fill --base main -R {}`.", task.branch, task.repo),
    };
    filled(
        FOLLOWUP,
        &[
            ("{issue}", &issue(task.issue_number)),
            ("{repo}", &task.repo),
            ("{worktree}", &task.worktree),
            ("{branch}", &task.branch),
            ("{request}", &task.request),
            ("{wishes}", &added("The boss", &task.waiting)),
            ("{reason}", &reason),
            ("{pr}", &pr),
            ("{left}", left),
        ],
    )
}

/// One fault as the next brief tells it; `None` when it names no fault (Python's `KeyError`).
#[must_use]
pub fn in_words(fault: &Map<String, Value>) -> Option<String> {
    let said = |key| value::str_or(fault.get(key), "(not said)");
    Some(format!("{}\nShown by: {}\nWhere: {}", value::str(fault.get("fault")?), said("shown"), said("where")))
}

/// Why a pull request cannot be applied as it is, or nothing.
#[must_use]
pub fn broken(pr: &PullRequest) -> String {
    let upper = |value| text::upper(&value::str_or(value, ""));
    if upper(Some(&pr.mergeable)) == "CONFLICTING" {
        return "main과 충돌해요".to_owned();
    }
    let failed: Vec<String> = pr
        .checks
        .iter()
        .flatten()
        .filter(|check| {
            check.get("workflowName").is_some_and(value::truthy)
                && matches!(upper(check.get("conclusion")).as_str(), "FAILURE" | "CANCELLED" | "TIMED_OUT")
        })
        .map(|check| value::str_or(check.get("name"), "?"))
        .collect();
    if failed.is_empty() { String::new() } else { format!("CI 검사가 실패했어요: {}", failed.join(", ")) }
}

/// Numbers and paths only: a title is anybody's to write, and so is all of a pull request from a fork.
#[must_use]
pub fn pr_files(prs: &BTreeMap<i64, PullRequest>) -> String {
    prs.iter()
        .filter(|(_, pr)| !value::truthy(&pr.cross_repository))
        .map(|(number, pr)| {
            let paths = pr.files.iter().flatten().take(12).map(|file| value::str(file.get("path").unwrap_or(&Value::Null)));
            format!("- #{number}: {}", paths.collect::<Vec<_>>().join(", "))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What the last turn was given is still to be done.
pub fn came_to_nothing(turn: &mut Turn) {
    turn.given.append(&mut turn.waiting);
    std::mem::swap(&mut turn.given, &mut turn.waiting);
    turn.handed.append(&mut turn.found);
    std::mem::swap(&mut turn.handed, &mut turn.found);
}

/// What has become of the faults that this turn was given, by the `left` of its result. An implementer that does not say so has
/// not mended them all.
pub fn account(turn: &mut Turn, left: Option<&Value>) {
    if turn.handed.is_empty() {
        return;
    }
    match left.and_then(Value::as_array).filter(|left| left.iter().all(Value::is_string)) {
        Some(left) => turn.left.extend(
            left.iter()
                .filter_map(Value::as_str)
                .map(text::strip)
                .filter(|one| !one.is_empty())
                .map(|one| text::slice_chars(one, None, Some(200))),
        ),
        None => turn.unaccounted = true,
    }
    turn.handed.clear();
}

#[cfg(test)]
mod tests {
    use super::{Task, Turn, account, build_brief, came_to_nothing};
    use serde_json::json;

    fn words(of: &[&str]) -> Vec<String> {
        of.iter().map(|one| (*one).to_owned()).collect()
    }

    #[test]
    fn a_wish_that_holds_a_places_name_stays_as_he_said_it() {
        let task = Task {
            request: "{title}".to_owned(),
            repo: "o/r".to_owned(),
            issue_number: None,
            branch: String::new(),
            worktree: String::new(),
            pr_number: None,
            waiting: Vec::new(),
            found: Vec::new(),
            mended: false,
        };
        assert!(build_brief(&task, "a title", "").contains("The boss asked by voice: \"{title}\"\nIssue title: a title\n"));
    }

    #[test]
    fn a_turn_that_came_to_nothing_gives_back_what_it_was_given_in_front() {
        let mut turn = Turn { waiting: words(&["new"]), given: words(&["old"]), handed: words(&["fault"]), ..Turn::default() };
        came_to_nothing(&mut turn);
        assert_eq!((turn.waiting, turn.given), (words(&["old", "new"]), Vec::new()));
        assert_eq!((turn.found, turn.handed), (words(&["fault"]), Vec::new()));
    }

    #[test]
    fn faults_that_are_not_accounted_for_in_texts_count_as_unmended() {
        let given = || Turn { handed: words(&["fault"]), ..Turn::default() };
        let mut told = given();
        account(&mut told, Some(&json!([" why ", "  "])));
        assert_eq!((told.left, told.unaccounted, told.handed), (words(&["why"]), false, Vec::new()));
        for silent in [None, Some(json!("all")), Some(json!(["why", 1]))] {
            let mut turn = given();
            account(&mut turn, silent.as_ref());
            assert!(turn.unaccounted && turn.left.is_empty() && turn.handed.is_empty());
        }
    }
}
