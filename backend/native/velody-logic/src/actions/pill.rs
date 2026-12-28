//! What a phone's screen shows of the work that waits or runs: the pills of the agent's jobs and of the app's changes.

use super::{Job, Patterns};
use crate::py::{re::Re, re::ReError, text};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};

const QUEUE_CHARS: usize = 16; // the words of a pill on the screen: longer is cut at a word
const QUEUE_STATES: [&str; 3] = ["ask", "run", "wait"];
/// What is left of a verb whose deed was cut off.
const STUB: [&str; 10] = ["말", "해", "한", "할", "보", "봐", "준", "줘", "받", "쓴"];

/// The text before the first match.
fn before<'a>(pattern: &Re, words: &'a str) -> Result<&'a str, ReError> {
    let at = pattern.search(words)?.and_then(|m| m.byte_span(0)).and_then(|(start, _)| words.get(..start));
    Ok(at.unwrap_or(words))
}

/// The words of a job on a pill: its order without what is not the deed itself ("새 메일 알려 줘" -> "새 메일"): not to whom
/// it is said, not the plea, not a second deed, not the particle of its last word. What is left is cut at a word; a request
/// that is a plea alone keeps its words.
///
/// # Errors
/// When a pattern fails.
pub fn pill(patterns: &Patterns, order: &str) -> Result<String, ReError> {
    let first = before(&patterns.sentence_end, text::strip(order))?;
    let said = patterns.front.sub("", first)?;
    let mut words = text::strip(before(&patterns.clause, &said)?).to_owned();
    for _ in 0..3 {
        let cut = patterns.plea.sub("", &words)?;
        let cut = text::strip(&cut);
        if cut == words {
            break;
        }
        words = cut.to_owned();
    }
    let mut parts = text::split(&words);
    if parts.len() > 1 && parts.last().is_some_and(|last| STUB.contains(last)) {
        parts.pop(); // "지어서 말"
    }
    let stem;
    if let Some(&last) = parts.last() {
        stem = patterns.link.sub("", last)?;
        let after_object = parts.iter().rev().nth(1).is_some_and(|object| object.ends_with(['을', '를']));
        if stem.len() < last.len() && stem.chars().count() <= 3 && after_object {
            parts.pop(); // "세 개를 지어": a verb after its object; the pill ends with the thing itself
        } else if let Some(last) = parts.last_mut() {
            *last = &stem;
        }
    }
    let cut;
    if let Some(last) = parts.last_mut()
        && last.chars().count() > 1
    {
        cut = patterns.part.sub("", last)?;
        *last = &cut;
    }
    let mut words = parts.join(" ");
    if words.is_empty() {
        words = text::split(order).join(" ");
    }
    if words.chars().count() <= QUEUE_CHARS {
        return Ok(words);
    }
    let cut: String = words.chars().take(QUEUE_CHARS - 1).collect();
    let head = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    let head = if head.is_empty() { words.chars().take(QUEUE_CHARS - 2).collect() } else { head.to_owned() };
    Ok(format!("{head}…"))
}

/// One pill: `t` its words; `s` "ask" (it waits for his button), "run" or "wait" (for its turn); `p` whether it reads his
/// mail or calendar.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pill {
    pub id: String,
    pub t: String,
    pub s: String,
    pub p: bool,
    #[serde(rename = "do", default, skip_serializing_if = "Option::is_none")]
    pub does: Option<String>,
}

/// What a phone's screen shows of the sub-tasks of his agent that are not over. The one that waits for him comes first.
/// `more`: pills that are not the agent's own jobs.
///
/// # Errors
/// When a pattern fails.
pub fn queue_of(patterns: &Patterns, jobs: &[Job], more: &[Pill]) -> Result<Vec<Pill>, ReError> {
    let mut pills = Vec::new();
    for job in jobs.iter().filter(|job| job.state == "working") {
        let s = if !job.waits.is_empty() {
            "ask"
        } else if job.launched {
            "run"
        } else {
            "wait"
        };
        pills.push(Pill { id: job.id.clone(), t: pill(patterns, &job.order)?, s: s.to_owned(), p: job.private, does: None });
    }
    pills.extend_from_slice(more);
    let mut lines = QUEUE_STATES.map(|state| pills.iter().filter(|pill| pill.s == state).cloned().collect::<Vec<_>>());
    if let Some(ask) = lines.first_mut() {
        ask.sort_by_key(|pill| pill.does.is_none());
    }
    let mut lines = lines.map(VecDeque::from);
    let mut ordered = Vec::new();
    // one of each kind in turn: on a narrow screen, what is cut off is the second of a kind, never a kind itself
    while lines.iter().any(|line| !line.is_empty()) {
        ordered.extend(lines.iter_mut().filter_map(VecDeque::pop_front));
    }
    Ok(ordered)
}

/// A change of the app that is not over, as much as these rules read it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Change {
    pub id: String,
    pub stage: String,
    pub twins: Vec<String>,
    pub issue_number: i64,
    /// GitHub was asked to merge it, and nobody knows whether it has.
    pub unsure: bool,
}

/// What he is to decide, by its place: of changes that are the same only the newest, and none that is closed with one he has
/// agreed to (`agreed`, and `closing` with them). One that may have been merged is always there: nothing else settles it.
#[must_use]
pub fn decisions(changes: &[Change], agreed: &BTreeSet<&str>, closing: &BTreeSet<&str>) -> Vec<usize> {
    let waits = |change: &&Change| {
        let id = change.id.as_str();
        ["asked", "awaiting_approval", "failed"].contains(&change.stage.as_str())
            && !agreed.contains(id)
            && (change.unsure || !closing.contains(id))
    };
    let waiting: Vec<&Change> = changes.iter().filter(waits).collect();
    let newer = |change: &Change| waiting.iter().any(|other| change.twins.contains(&other.id) && other.issue_number > change.issue_number);
    changes.iter().enumerate().filter(|(_, change)| waits(change) && (change.unsure || !newer(change))).map(|(at, _)| at).collect()
}

/// The changes that are worked on, by their place.
#[must_use]
pub fn work(changes: &[Change]) -> Vec<usize> {
    let at_work = |change: &Change| ["implementing", "reviewing", "queued", "applying"].contains(&change.stage.as_str());
    changes.iter().enumerate().filter(|(_, change)| at_work(change)).map(|(at, _)| at).collect()
}

/// How many changes of the app wait for his decision and how many are worked on. Not their words: somebody may look at the
/// screen with him.
#[must_use]
pub fn change_pills(decisions: usize, work: usize) -> Vec<Pill> {
    let pill =
        |id: &str, t: String, s: &str, does: &str| Pill { id: id.to_owned(), t, s: s.to_owned(), p: false, does: Some(does.to_owned()) };
    let mut pills = Vec::new();
    if decisions > 0 {
        pills.push(pill("dev-inbox", format!("Decisions: {decisions}"), "ask", "dev_list"));
    }
    if work > 0 {
        pills.push(pill("dev-work", format!("App tasks: {work}"), "run", "dev_work"));
    }
    pills
}
