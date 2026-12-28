//! Which request takes the place of which, whether something was meant for her, and what of the agent's work is in view.

use super::{Job, Patterns, Wrong};
use crate::agent_reach::TAB_LIST;
use crate::answer::{Line, Turn};
use crate::booked::{self, BookedError, Spec};
use crate::py::{date::DateTime, re::ReError};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::ops::Range;

/// Not given up when the boss says something else instead.
pub const ORDERS: [&str; 8] = ["agent", "job", "allow", "dev", "memory", "approve", "reject", "later"];
const JOBS_IN_VIEW: usize = 5;
/// So long after news from his mail, his calendar or his files nothing she says is kept.
pub const PRIVATE_S: f64 = 3600.0;
/// What goes on from a change of his mail or calendar (`agent_acts.PRIVATE_ACTS`).
const PRIVATE_ACTS: [&str; 5] = ["cal_add", "cal_change", "cal_delete", "mail", "mail_move"];

/// What of the conversation goes when `older` had not been asked: with the wrong name in it, and an answer about that name,
/// the mind takes the right one for misheard. `None`: nothing of it.
///
/// # Errors
/// When the pattern fails.
pub fn without(patterns: &Patterns, talk: &[(String, Line)], older: &Turn) -> Result<Option<Range<usize>>, ReError> {
    let said = patterns.norm(if older.said.is_empty() { &older.heard } else { &older.said })?;
    for (at, (role, line)) in talk.iter().enumerate().rev() {
        if role == "user" && patterns.norm(&line.text)? == said {
            let after = talk.iter().skip(at.saturating_add(1)).position(|(role, _)| role == "user");
            let end = after.map_or(talk.len(), |found| at.saturating_add(1).saturating_add(found));
            return Ok(Some(at..end));
        }
    }
    Ok(None)
}

/// Whether his words hold no order of their own: about songs, they say more about the ones he has just asked for.
#[must_use]
pub fn adds(patterns: &Patterns, words: &str) -> bool {
    let phrases = &patterns.answer.phrases;
    !words.is_empty() && !phrases.requests(words) && !phrases.withdraws(words)
}

/// Whether a request takes the place of the older one the mind says it corrects. What only says more about it does nothing
/// instead, so the older one goes on.
#[must_use]
pub fn replaces(patterns: &Patterns, turn: &Turn) -> bool {
    let template = turn.template.as_str();
    patterns.answer.phrases.withdraws(&turn.heard)
        || !["chat", "memory"].contains(&template) && !(template == "music" && adds(patterns, &turn.words))
}

/// How the phone talks with him.
#[derive(Clone, Copy, Debug)]
pub struct Talk<'a> {
    pub mode: &'a str,
    pub haru: bool,
    pub quiet: bool,
}

/// Whether the Omni conversation is live and must stay uninterrupted by background work. A muted one is not.
#[must_use]
pub fn live(talk: Talk<'_>) -> bool {
    talk.mode == "continuous" && talk.haru && !talk.quiet
}

/// Whether words the mind took for somebody else's are a request to Velody all the same: she was called or tapped
/// (`addressed`), or they only point at something ("이거 해 줘"). Haru answers what it has heard, and lyrics are nobody's request.
///
/// # Errors
/// When a pattern fails.
pub fn asks_her(patterns: &Patterns, live: bool, turn: &Turn, addressed: bool, music: bool) -> Result<bool, Wrong> {
    if live || !turn.reply_to.is_empty() || !patterns.answer.phrases.requests(&turn.words) {
        return Ok(false);
    }
    Ok(addressed || !music && !crate::consent::names_something(&turn.words)?)
}

/// Whether what was found for a request is still wanted: he has not asked for other music meanwhile.
#[must_use]
pub fn wanted(request: i64, counting: Option<i64>) -> bool {
    request == 0 || Some(request) == counting
}

/// The number of a request for music that counts from here on.
#[must_use]
pub const fn supersede(counting: Option<i64>) -> i64 {
    match counting {
        Some(counting) => counting.saturating_add(1),
        None => 1,
    }
}

/// What becomes of an answer that is not wanted any more.
#[derive(Debug, Default)]
pub struct Dropped {
    /// The requests, by their place, whose voice is to say nothing more.
    pub silence: Vec<usize>,
    pub cancel: bool,
}

/// An order is never taken back this way: the mind's word for it is not enough. While it is not known yet whether one is in
/// it, the turn goes on, and ends by itself if there is none.
pub fn drop_turn(turn: &mut Turn) -> Dropped {
    if turn.answered {
        return Dropped::default();
    }
    turn.corrected = true;
    if !(turn.began && i64::try_from(turn.steps.len()).unwrap_or(i64::MAX) >= turn.requests) {
        return Dropped::default();
    }
    let order = |step: &Turn| ORDERS.contains(&step.template.as_str());
    Dropped {
        silence: turn.steps.iter().enumerate().filter(|(_, step)| !order(step)).map(|(at, _)| at).collect(),
        cancel: !turn.steps.iter().any(order),
    }
}

/// Whether what a job says may hold something of his. The bare names of his tabs are nothing: every order to a tab looks at them.
#[must_use]
pub fn holds_his(read: &[String]) -> bool {
    read.iter().any(|one| one != TAB_LIST)
}

/// Whether a job that goes on with another one must be one that reads his mail or calendar: the one before was one, or
/// wanted something changed there.
#[must_use]
pub fn about_his(private: bool, wanted: &[String]) -> bool {
    private || wanted.iter().any(|kind| PRIVATE_ACTS.contains(&kind.as_str()))
}

/// Whether she has told him a moment ago what stands in his mail or a calendar, or what a job has found, or the mind can
/// see it. What the mind writes now may hold some of it. `private_until`, `files_until`: 0 when she has not.
#[must_use]
pub fn confides(now: f64, private_until: f64, files_until: f64, jobs: &[Job]) -> bool {
    confides_mail(now, private_until)
        || now < files_until
        || jobs.iter().any(|job| still_in_view(&job.state, job.ended, now) && holds_his(&job.read))
}

/// Whether the mind may still see what a job says.
#[must_use]
pub fn still_in_view(state: &str, ended: f64, now: f64) -> bool {
    state == "working" || state == "done" && now - ended < PRIVATE_S
}

/// Whether she has told him from his mail or calendar a moment ago. That is not drawn, either.
#[must_use]
pub fn confides_mail(now: f64, private_until: f64) -> bool {
    now < private_until
}

/// The job as the mind reads of it. `doing`: what the agent says it is at, "" when it says nothing.
fn told(patterns: &Patterns, job: &Job, now: f64, doing: &str, fresh: bool) -> Result<String, Wrong> {
    if job.state == "working" {
        let minutes = ((now - job.at) / 60.0).trunc() + 0.0;
        let mut state = if now - job.at >= 60.0 { format!("하는 중, {minutes}분째.") } else { "방금 시작했다.".to_owned() };
        if !job.launched {
            state.push_str(" 다른 일과 함께 돌 수 없어서 하던 일이 끝나야 시작한다. 지금은 차례를 기다린다.");
        }
        if !job.waits.is_empty() {
            state.push_str(" 보스의 버튼을 기다린다");
            if !job.private {
                state.push_str(": ");
                state.push_str(&job.waits);
            }
        } else if !doing.is_empty() {
            state.push_str(" 지금: ");
            state.push_str(doing);
        }
        return Ok(state);
    }
    let over = match job.state.as_str() {
        "done" => "끝났다",
        "failed" => "끝내지 못했다",
        "stopped" => "보스가 멈췄다",
        _ => return Err(Wrong::Missing),
    };
    let minutes = ((now - job.ended) / 60.0).trunc() + 0.0;
    let mut state = format!("{over}, {minutes}분 전.");
    if !job.result.is_empty() && fresh {
        state.push_str(" 결과: ");
        state.extend(patterns.answer.phrases.spoken(&job.result).chars().take(300));
    }
    Ok(state)
}

/// What the agent is at and what it has done lately, so that he is told at once when he asks: the lines, and the jobs of
/// them by their place in `jobs`, in the order of their numbers. `gone`: those of a request that he has corrected.
/// `doing`: what the agent says a job is at; asked only of one that runs and waits for no button.
///
/// # Errors
/// [`Wrong::Missing`] for a job in a state that is not known.
pub fn jobs_in_view(
    patterns: &Patterns,
    jobs: &[Job],
    gone: &BTreeSet<&str>,
    now: f64,
    mut doing: impl FnMut(&Job) -> String,
) -> Result<(String, Vec<usize>), Wrong> {
    let there: Vec<usize> = jobs.iter().enumerate().filter(|(_, job)| !gone.contains(job.id.as_str())).map(|(at, _)| at).collect();
    let latest = there.get(there.len().saturating_sub(JOBS_IN_VIEW)..).unwrap_or_default();
    let in_view = |job: &Job| !job.private || job.state == "working" || now - job.ended < PRIVATE_S;
    let (mut lines, mut shown) = (String::new(), Vec::new());
    for (at, job) in latest.iter().filter_map(|&at| jobs.get(at).filter(|job| in_view(job)).map(|job| (at, job))) {
        shown.push(at);
        // what stands in his files is in view no longer than what she said of it
        let fresh = job.state != "working" && (now - job.ended < PRIVATE_S || !holds_his(&job.read));
        let order: String = job.order.chars().take(100).collect();
        let says = if job.state == "working" && job.waits.is_empty() { doing(job) } else { String::new() };
        let state = told(patterns, job, now, &says, fresh)?;
        lines.push_str(&format!("\n{}. \"{order}\" {state}", shown.len()));
    }
    Ok((lines, shown))
}

/// What he has booked, as the mind numbers it.
#[derive(Deserialize)]
pub struct Entry {
    pub id: String,
    pub spec: Spec,
    pub what: String,
    pub remind: bool,
    pub next: f64,
}

/// # Errors
/// When a time cannot be said.
pub fn booked_in_view(entries: &[Entry], now: DateTime) -> Result<String, BookedError> {
    let mut lines = String::new();
    for (n, entry) in entries.iter().enumerate() {
        let what: String = entry.what.chars().take(100).collect();
        let who = if entry.remind { "알려 주기" } else { "에이전트가 할 일" };
        let (said, next) = (booked::said(&entry.spec, now)?, booked::moment(entry.next, now)?);
        lines.push_str(&format!("\n{}. {said} \"{what}\" ({who}), 다음: {next}", n.saturating_add(1)));
    }
    Ok(lines)
}

/// The booking the mind means by `number`, by its place among `booked`.
#[must_use]
pub fn numbered(booked: usize, number: i64) -> Option<usize> {
    usize::try_from(number).ok()?.checked_sub(1).filter(|&at| at < booked)
}

/// # Errors
/// When a time cannot be said.
pub fn booked_words(spec: &Spec, remind: bool, now: DateTime) -> Result<String, BookedError> {
    let will = if remind { "알려 드릴게요" } else { "해 두고 알려 드릴게요" };
    Ok(format!("{} {will}", booked::said(spec, now)?))
}

/// Whether what was found for a request is kept for what he asks next: what an older request finds late does not replace it.
#[must_use]
pub fn keeps(at: f64, research_at: f64) -> bool {
    at >= research_at
}
