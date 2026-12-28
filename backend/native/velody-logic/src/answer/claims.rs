//! What Velody may say about what was done: whether a sentence claims or promises something, and whether it fits what was carried out.

use super::{Patterns, Turn, Wrong};
use crate::consent::about_tabs;
use crate::py::{re::Re, re::ReError, text, value};
use serde::Serialize;
use serde_json::Value;

/// What each template is for, and whether its answer does something.
const TEMPLATES: [(&str, bool); 25] = [
    ("chat", false),
    ("recall", false),
    ("weather", false),
    ("schedule", false),
    ("time", false),
    ("rex_status", false),
    ("screen", false),
    ("unable", false),
    ("none", false),
    ("research", true),
    ("explain", true),
    ("speech", true),
    ("agent", true),
    ("job", true),
    ("allow", true),
    ("music", true),
    ("song", true),
    ("clear", true),
    ("dev", true),
    ("memory", true),
    ("archive", true),
    ("approve", true),
    ("reject", true),
    ("navigate", true),
    ("later", true),
];

/// # Errors
/// [`Wrong::Template`] for one that is not known.
pub fn does(template: &str) -> Result<bool, Wrong> {
    TEMPLATES.iter().find(|(name, _)| *name == template).map(|&(_, does)| does).ok_or(Wrong::Template)
}

/// What is never spoken or done on the word of a quick answer.
const WEIGHTY: [&str; 4] = ["dev", "approve", "reject", "unable"];
/// What somebody else does later: the answer can say that it was handed over, not that it is done.
pub const DELEGATED: [&str; 3] = ["dev", "agent", "research"];

/// Which deeds an action of a template can have been.
fn deeds_of(template: &str) -> Option<&'static [&'static str]> {
    Some(match template {
        "clear" => &["clear"],
        "memory" => &["memory"],
        "music" => &["music", "clear"],
        "song" => &["music"],
        "approve" => &["hand", "update", "music", "memory"],
        "reject" => &["update", "music"],
        _ => return None,
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct Button {
    pub label: String,
    pub answer: String,
}

/// The model's question with buttons.
pub struct Asked {
    pub text: String,
    pub buttons: Vec<Button>,
    /// The button that does the action, when one is clearly meant.
    pub does: Option<usize>,
}

const BUTTONS: usize = 4;

/// # Errors
/// When a pattern fails.
pub fn declines(patterns: &Patterns, words: &str) -> Result<bool, ReError> {
    hit(&patterns.declines, words)
}

fn hit(pattern: &Re, words: &str) -> Result<bool, ReError> {
    Ok(pattern.search(words)?.is_some())
}

/// The model's question, or `None` when it cannot be answered with buttons. `ready`: an action stands behind it; the button
/// that does it is the one that says so, wherever it stands. The others, and all of them when none does so clearly, are read
/// as his words.
///
/// # Errors
/// When a pattern fails.
pub fn read_question(patterns: &Patterns, raw: &Value, ready: bool) -> Result<Option<Asked>, ReError> {
    let Some(written) = raw.get("buttons").and_then(Value::as_array) else { return Ok(None) };
    let text = patterns.phrases.spoken(&value::some(raw, "text").map(value::str).unwrap_or_default());
    let written: Vec<(&Value, Button)> = written
        .iter()
        .take(BUTTONS)
        .filter_map(|button| {
            let (label, answer) = (value::some(button, "label")?, value::some(button, "answer")?);
            let cut = |of: &Value, most| text::strip(&value::str(of)).chars().take(most).collect();
            Some((button, Button { label: cut(label, 24), answer: cut(answer, 120) }))
        })
        .collect();
    let differ = written.first().is_some_and(|(_, first)| written.iter().any(|(_, other)| other.answer != first.answer));
    if text.is_empty() || !differ {
        return Ok(None);
    }
    let mut does = None;
    if ready {
        let mut agree = Vec::new();
        for (n, (_, button)) in written.iter().enumerate() {
            if !declines(patterns, &format!("{} {}", button.label, button.answer))? {
                agree.push(n);
            }
        }
        let marked: Vec<usize> = agree
            .iter()
            .copied()
            .filter(|&n| written.get(n).and_then(|(button, _)| button.get("do")) == Some(&Value::Bool(true)))
            .collect();
        if let &[chosen] = if marked.is_empty() { agree.as_slice() } else { marked.as_slice() } {
            does = Some(chosen);
        }
    }
    Ok(Some(Asked { text, buttons: written.into_iter().map(|(_, button)| button).collect(), does }))
}

const ENDS: &str = " .!~…";

/// Whether the syllable at the end of a verb has the final consonant `tail`.
fn ends_in(syllable: Option<&str>, tail: u32) -> bool {
    syllable
        .and_then(|s| s.chars().next())
        .is_some_and(|c| i64::from(u32::from(c)).saturating_sub(0xAC00).rem_euclid(28) == i64::from(tail))
}

/// The day his words name, as they name it.
///
/// # Errors
/// When a pattern fails.
pub fn named_day<'a>(patterns: &Patterns, words: &'a str) -> Result<Option<&'a str>, ReError> {
    Ok(patterns.named_day.search(words)?.and_then(|m| m.group(0)))
}

/// Whether he speaks of his servers, tabs, files and the like.
///
/// # Errors
/// When a pattern fails.
pub fn speaks_of_work(patterns: &Patterns, words: &str) -> Result<bool, ReError> {
    hit(&patterns.work, words)
}

/// Whether a sentence asks him for his yes or no.
#[must_use]
pub fn asks_leave(sentence: &str) -> bool {
    let sentence = sentence.strip_suffix('\n').unwrap_or(sentence); // Python's `$`
    ["까요?", "래요?", "시겠어요?", "나요?"].iter().any(|end| sentence.ends_with(end))
}

/// Whether Velody says that she will do something ("치워 둘게요", "확인하겠습니다"): the ending of the verb tells.
///
/// # Errors
/// When a pattern fails.
pub fn promises(patterns: &Patterns, sentence: &str) -> Result<bool, ReError> {
    let cut = text::rstrip_of(sentence, ENDS);
    // "말씀해 주시면 할게요": it is up to him
    if hit(&patterns.denied, sentence)? || hit(&patterns.asking, sentence)? || hit(&patterns.condition, sentence)? {
        return Ok(false);
    }
    // ㄹ게요, not 가게
    Ok(patterns.promise.search(cut)?.is_some_and(|m| m.group(1).is_none() || ends_in(m.group(1), 8)))
}

/// Whether it is never said or done on a quick answer. The boss's own agent works in a box; an order for a tab goes to
/// an agent nobody holds back.
#[must_use]
pub fn weighty(template: &str, heard: &str) -> bool {
    WEIGHTY.contains(&template) || template == "agent" && about_tabs(heard)
}

/// Whether he has corrected the utterance meanwhile and nobody waits for this part of it. An order in it still counts.
#[must_use]
pub fn turn_over(turn: &Turn, step: &Turn) -> bool {
    turn.corrected
        && ["chat", "recall", "time", "weather", "schedule", "rex_status", "research", "screen", "music"].contains(&step.template.as_str())
}

/// Whether Velody says that she has done something, or is at it.
///
/// # Errors
/// When a pattern fails.
pub fn deed(patterns: &Patterns, sentence: &str) -> Result<bool, ReError> {
    let sentence = text::rstrip_of(sentence, ENDS);
    Ok(hit(&patterns.deed, sentence)? && !hit(&patterns.denied, sentence)?)
}

/// Whether it is told as done, by whomever ("알람 맞췄어요"): the past tense of the verb tells, unless it is denied.
///
/// # Errors
/// When a pattern fails.
pub fn claims_done(patterns: &Patterns, sentence: &str) -> Result<bool, ReError> {
    let found = patterns.done.search(text::rstrip_of(sentence, ENDS))?;
    // ends in ㅆ
    let past = found.and_then(|m| m.group(1)).is_some_and(|verb| ends_in(Some(verb), 20) && !"있겠".contains(verb));
    Ok(past && !hit(&patterns.denied, sentence)?)
}

/// Whether the words of an answer that has done nothing claim or promise that it has.
///
/// # Errors
/// [`Wrong::Template`] for a template that is not known.
pub fn unbacked(patterns: &Patterns, step: &Turn, sentence: &str) -> Result<bool, Wrong> {
    if step.backed {
        return Ok(false);
    }
    let template = step.template.as_str();
    if template == "job" {
        // it tells what the agent has done; only that something was stopped is a deed of hers
        return Ok(hit(&patterns.stopped, sentence)? && (promises(patterns, sentence)? || claims_done(patterns, sentence)?));
    }
    if promises(patterns, sentence)? {
        return Ok(true);
    }
    if template == "unable" {
        return Ok(claims_done(patterns, sentence)?);
    }
    let claims = template != "research" && (template == "chat" || does(template)?) || value::truthy(&step.action);
    Ok(claims && deed(patterns, sentence)?)
}

/// Whether the sentence about an action does not fit what was carried out. `words`: what it is about; "" for what he said.
///
/// # Errors
/// When a pattern fails.
pub fn misstates(patterns: &Patterns, step: &Turn, sentence: &str, words: &str) -> Result<bool, ReError> {
    if text::strip(sentence).is_empty() || sentence.contains("{\"") {
        return Ok(true);
    }
    if !step.done.is_empty() && hit(&patterns.settles, sentence)? {
        return Ok(true);
    }
    let words = if words.is_empty() { &step.heard } else { words };
    let template = step.template.as_str();
    // what is kept or handed over is what the boss said, to the digit
    if (template == "memory" || DELEGATED.contains(&template)) && patterns.phrases.misquotes(sentence, words, true) {
        return Ok(true);
    }
    if DELEGATED.contains(&template) {
        let late = hit(&patterns.time, words)? && hit(&patterns.at_once, sentence)? && !hit(&patterns.at_once, words)?;
        return Ok(late || claims_done(patterns, sentence)? && !hit(&patterns.handed, sentence)?);
    }
    let Some(kinds) = deeds_of(template) else { return Ok(false) };
    if !deed(patterns, sentence)? {
        return Ok(false);
    }
    let (mut own, mut foreign) = (false, false);
    for (kind, way) in &patterns.deeds {
        if kinds.contains(kind) {
            own = own || hit(way, sentence)?;
        } else if *kind != "other" {
            foreign = foreign || hit(way, sentence)?;
        }
    }
    Ok(foreign && !own)
}
