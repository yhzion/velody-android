//! The tables and rules of `backend/stage/models.py`: who stands in for a model, how long one that failed rests, and whose turn
//! it is at a provider. The ranks are `streams::{HANDS, RICHER, AHEAD}`; the asking, the waiting and the clock are the caller's.

use crate::model_choice::{DMVM_FLASH, DMVM_NANO};
use crate::streams::AHEAD;

/// Who stands in for the chosen model, in this order.
pub const FALLBACKS: [&str; 7] = [
    "zai/glm-5.4",
    "anthropic/claude-opus-5-6",
    "anthropic/claude-sonnet-5-6",
    "opencode-go/gemini-4-argon",
    "opencode-go/kimi-k3.1-pro",
    DMVM_FLASH,
    DMVM_NANO,
];
/// Streams at once that prepare something nobody has asked for.
const BACKGROUND: usize = 2;
/// A model that has not even taken the call after so long gets a rival.
pub const ANSWER_S: f64 = 8.0;
/// One that has may think for so long before its first word.
pub const THINK_S: f64 = 14.0;
/// Where he waits for the first word: a model that begins at once has begun by now, so it is asked a second time.
pub const EAGER_S: f64 = 1.3;
/// One that stops in the middle for so long is gone.
pub const SILENCE_S: f64 = 9.0;
/// What is prepared ahead may be thought about.
pub const UNHURRIED_S: f64 = 90.0;
/// `lookup.py`: seconds until the caller's own model is asked as well; whoever speaks first is heard.
pub const QUICK_PATIENCE_S: f64 = 2.0;

pub fn provider(model: &str) -> &str {
    model.split_once('/').map_or("gpt", |(provider, _)| provider)
}

/// Streams at once that a provider serves at full speed.
pub fn places(provider: &str) -> usize {
    match provider {
        "local" | "anthropic" | "datamaker" => 16,
        "opencode-go" => 10,
        "zai" => 2,
        "coralbricks" => 1,
        _ => 4,
    }
}

/// The chosen model and those that stand in for it, the ones known to be in trouble last.
pub fn line_up(model: &str, resting: impl Fn(&str) -> bool) -> Vec<&str> {
    let others = FALLBACKS.into_iter().filter(|other| *other != model);
    let (mut ready, late): (Vec<&str>, Vec<&str>) = std::iter::once(model).chain(others).partition(|one| !resting(one));
    ready.extend(late);
    ready
}

/// Whose turn it is in `chain`, by its place there: the first, but one that only stands in is passed over while whoever asks would
/// have to wait for a place at its provider and a later one, not in trouble, has one free. The `chosen` model is waited for.
pub fn passing_over<'a>(
    chain: impl IntoIterator<Item = &'a String>,
    chosen: &str,
    lets_in: impl Fn(&str) -> bool,
    resting: impl Fn(&str) -> bool,
) -> usize {
    let mut chain = chain.into_iter();
    if chain.next().is_none_or(|first| first == chosen || lets_in(first)) {
        return 0;
    }
    chain.position(|model| !resting(model) && lets_in(model)).map_or(0, |after| after.saturating_add(1))
}

/// How long a model that just failed is asked last. `refused`: the status of an answer that turned the call down, and what its
/// `Retry-After` said.
pub fn rest_s(refused: Option<(u16, Option<f64>)>) -> f64 {
    let seconds = match refused {
        Some((status, after)) => after.filter(|after| *after != 0.0).unwrap_or(match status {
            429 => 60.0,
            401..=404 => 900.0,
            _ => 25.0,
        }),
        None => 25.0,
    };
    seconds.min(900.0) // a limit may be lifted earlier than announced
}

/// Which of those waiting at a provider of so many `places` is let in next: the lowest rank, among equals the one that asked
/// first. `waiting`: rank and number of the call. What is prepared ahead never fills more than two places, and leaves one free.
pub fn next_in(places: usize, inside: impl ExactSizeIterator<Item = i64>, waiting: impl Iterator<Item = (i64, u64)>) -> Option<usize> {
    if inside.len() >= places {
        return None;
    }
    let (at, (rank, _)) = waiting.enumerate().min_by_key(|(_, one)| *one)?;
    let spare = places.saturating_sub(1).max(1);
    (rank != AHEAD || inside.filter(|rank| *rank == AHEAD).count() < BACKGROUND.min(spare)).then_some(at)
}
