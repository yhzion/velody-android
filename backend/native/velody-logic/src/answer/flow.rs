//! What one call of the mind has left open, and what of it may be said or done next.

use super::{Patterns, Turn, Wrong, claims};
use crate::py::{text, value};
use serde_json::Value;

/// The requests whose answer the mind has not written, though it has all it needs.
#[must_use]
pub fn left_open<'a>(steps: impl IntoIterator<Item = &'a Turn>) -> Vec<usize> {
    let open = |step: &Turn| !step.answered && !step.dropped && (step.found || step.facts.is_empty());
    steps.into_iter().enumerate().filter(|(_, step)| open(step)).map(|(at, _)| at).collect()
}

/// Whether the only request read is none for Velody.
#[must_use]
pub fn ends<'a>(steps: impl IntoIterator<Item = &'a Turn>) -> bool {
    let mut steps = steps.into_iter().peekable();
    steps.peek().is_some() && steps.all(|step| step.dropped)
}

/// Whether the next call takes its time: the reply to a question, what a second look has begun, and a choice among songs
/// for a mood. Everything else is answered quickly first.
#[must_use]
pub fn thinks<'a>(careful: bool, steps: impl IntoIterator<Item = &'a Turn>) -> bool {
    careful
        || steps
            .into_iter()
            .any(|step| value::truthy(&step.songs) && step.mood || claims::weighty(&step.template, &step.heard) && !step.answered)
}

/// Whether another request may follow one that needs no answer; the mind does not always count them.
#[must_use]
pub fn reads_on(requests: i64, steps: usize, dropped: &str) -> bool {
    requests > i64::try_from(steps).unwrap_or(i64::MAX) || !["none", "chat"].contains(&dropped)
}

/// Whether its words may be said while they are written: no action of its own stands behind them.
///
/// # Errors
/// [`Wrong::Template`] for a template that is not known.
pub fn talks(step: &Turn) -> Result<bool, Wrong> {
    let template = step.template.as_str();
    Ok(!claims::does(template)? && (template != "schedule" || step.found)
        || template == "research" && step.found && step.action == Value::Null
        || template == "job" && step.action == Value::Null)
}

/// The messages that are added for the mind: what it has written, if anything, and what it is told now.
pub fn say_to_mind<'a>(raw: &'a str, told: &'a str) -> impl Iterator<Item = (&'static str, &'a str)> {
    (!raw.is_empty()).then_some(("assistant", raw)).into_iter().chain([("user", told)])
}

/// Notes why a request is not carried out; its voice is to be closed.
pub fn refuse(refusals: &mut Vec<String>, step: &mut Turn, why: &str) {
    refusals.push(format!("{} ({}): {why}", step.template, step.ask.chars().take(80).collect::<String>()));
    step.answered = true;
}

/// Takes every finished sentence of the answer that is being written; those that claim what was not done are left out.
///
/// # Errors
/// [`Wrong::Template`] for a template that is not known.
pub fn speak(patterns: &Patterns, step: &mut Turn) -> Result<Vec<String>, Wrong> {
    let fresh = text::slice_chars(&step.say, Some(step.taken), None);
    let end = if step.whole {
        fresh.len()
    } else {
        patterns.sentence_end.finditer(&fresh)?.iter().filter_map(|m| m.byte_span(0)).map(|(_, end)| end).max().unwrap_or_default()
    };
    let mut given = Vec::new();
    let Some(finished) = fresh.get(..end).filter(|finished| !finished.is_empty()) else { return Ok(given) };
    step.taken = step.taken.saturating_add(i64::try_from(finished.chars().count()).unwrap_or(i64::MAX));
    for sentence in patterns.phrases.sentences(finished) {
        if claims::unbacked(patterns, step, &sentence)? {
            step.promised = true; // no action stands behind it
        } else {
            given.push(sentence);
        }
    }
    Ok(given)
}
