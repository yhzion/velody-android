//! What the model is told of the conversation and of what is on hand.

use super::{Line, Patterns, Turn, tail};
use crate::consent::TURNS_READ;
use crate::phrases;
use crate::py::{date::DateTime, num, text};
use serde_json::Value;
use std::borrow::Cow;

/// A line of the conversation. How far one of Velody's got before the boss spoke into it stands with it.
#[must_use]
pub fn as_said(line: &Line) -> Cow<'_, str> {
    if line.given {
        return Cow::Borrowed(&line.text);
    }
    let heard = line.heard.as_deref().unwrap_or_default();
    let heard = if heard.is_empty() { "next to nothing".to_owned() } else { format!("only \"{heard}\"") };
    Cow::Owned(format!("{} (cut off, he heard {heard})", line.text))
}

/// The conversation turn by turn: an answer spoken sentence by sentence is one turn.
#[must_use]
pub fn merged(transcript: &[(String, Line)]) -> Vec<(String, Line)> {
    let mut out: Vec<(String, Line)> = Vec::new();
    for (role, line) in transcript {
        let told = as_said(line);
        match out.last_mut() {
            Some((last, lines)) if last == role => {
                for (all, more) in [(&mut lines.text, line.text.as_str()), (lines.heard.get_or_insert_default(), line.heard())] {
                    all.push(' ');
                    all.push_str(more);
                }
                let all = lines.told.get_or_insert_default();
                all.push(' ');
                all.push_str(&told);
            }
            _ => out.push((
                role.clone(),
                Line { text: line.text.clone(), heard: Some(line.heard().to_owned()), told: Some(told.into_owned()), given: true },
            )),
        }
    }
    out
}

/// The conversation as the model reads it, each line cut to its last `limit` characters (0: whole).
#[must_use]
pub fn history(phrases: &phrases::Patterns, turns: &[(String, Line)], limit: i64) -> String {
    let lines: Vec<String> = turns
        .iter()
        .map(|(role, line)| {
            let spoken = phrases.spoken(line.told.as_deref().unwrap_or(&line.text));
            let who = if role == "user" { "Boss" } else { "벨로디" };
            format!("{who}: {}", tail(&text::split(&spoken).join(" "), limit))
        })
        .collect();
    if lines.is_empty() { "(none)".to_owned() } else { lines.join("\n") }
}

/// Facts as the model reads them, at most `limit` characters.
#[must_use]
pub fn as_facts(data: &Value, limit: i64) -> String {
    let written = match data {
        Value::String(said) => Cow::Borrowed(said.as_str()),
        other => Cow::Owned(num::json_dumps(other, false, false, false)),
    };
    text::slice_chars(&written, None, Some(limit))
}

/// What the model knows before it asks for anything. `on_hand`: what needs no looking up; an empty value is left out.
#[must_use]
pub fn situation(patterns: &Patterns, turn: &Turn, on_hand: &[(&str, &str)], now: DateTime) -> String {
    let civil = now.civil();
    let weekday = "월화수목금토일".chars().nth(usize::try_from(now.weekday()).unwrap_or_default()).unwrap_or('월');
    let mut lines = vec![format!(
        "Now: {:04}-{:02}-{:02} {weekday}요일 {} {}분",
        civil.year(),
        civil.month(),
        civil.day(),
        phrases::hour_ko(i64::from(civil.hour())),
        civil.minute()
    )];
    lines.extend(on_hand.iter().filter(|(_, value)| !value.is_empty()).map(|(name, value)| format!("{name}: {value}")));
    let recent = turn.turns.get(turn.turns.len().saturating_sub(TURNS_READ)..).unwrap_or_default();
    lines.push(format!("Recent talk:\n{}", history(&patterns.phrases, recent, 300)));
    if turn.touched {
        lines.push("(He said the words below by pressing a button on the screen.)".to_owned());
    }
    if !turn.reply_to.is_empty() {
        let choices = if turn.choices.is_empty() { String::new() } else { format!(" The choices: {}", turn.choices) };
        lines.push(format!("The words below are his reply to your question \"{}\". Go on from that reply.{choices}", turn.reply_to));
    }
    if let Some(follows) = &turn.follows {
        let answered = follows.answers.iter().map(as_said).collect::<Vec<_>>().join(" ");
        let part = if follows.answers.iter().all(|said| said.given) {
            "That part is answered: do not answer it again. "
        } else {
            "He did not hear the answer that was cut off: do not take it as said, give it again from the start, then answer what he added. "
        };
        lines.push(format!(
            "(When he had said \"{}\" you already answered \"{answered}\", and he went on and finished his sentence. {part}Apart from that answer nothing has been done yet. Answer all of what he said.)",
            follows.all_words
        ));
    }
    lines.push(format!("His words now: {}", turn.heard));
    lines.join("\n")
}
