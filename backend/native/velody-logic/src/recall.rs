//! What of `backend/recall.py` needs no numbers library and no database: the pieces that are searched, made of the rows of the
//! stores, and which of the ranked ones are told. The words themselves are kept, not somebody's account of them.

use crate::py::re::{Flags, Re, ReError};
use crate::py::{num, text};
use crate::streams::Ordered;
use sha1::{Digest, Sha1};
use std::cmp::Ordering;
use std::collections::HashMap;

/// An answer so long after his words belongs to something else, in seconds.
const ANSWERED_S: f64 = 180.0;
/// Characters of what was said around him that are one piece.
const PIECE: usize = 420;
/// So many facts about him come along in any case.
pub const FACTS: usize = 3;

/// key -> (when, words), in the order they were found.
pub type Pieces = Ordered<String, (f64, String)>;

/// `pieces[key] = piece`, and where it stands: `places` finds a key without looking through them all.
fn set(pieces: &mut Pieces, places: &mut HashMap<String, usize>, key: String, piece: (f64, String)) -> usize {
    let at = *places.entry(key.clone()).or_insert(pieces.0.len());
    match pieces.0.get_mut(at) {
        Some(kept) => kept.1 = piece,
        None => pieces.0.push((key, piece)),
    }
    at
}

/// His words with the answer to them, from (id, when, who, text).
pub fn talks<'a>(turns: impl IntoIterator<Item = (i64, f64, &'a str, &'a str)>) -> Pieces {
    let (mut pieces, mut places) = (Pieces::default(), HashMap::new());
    // the talk he last began, and when
    let mut last = None;
    for (id, at, who, said) in turns {
        if who == "user" {
            last = Some((set(&mut pieces, &mut places, format!("talk/{id}"), (at, format!("보스: {said}"))), at));
        } else if who == "assistant"
            && let Some((place, began)) = last
            && at - began < ANSWERED_S
            && let Some((_, (when, piece))) = pieces.0.get_mut(place)
            && piece.chars().count() < 900
        {
            (*when, *piece) = (began, format!("{piece}\n벨로디: {said}").chars().take(1200).collect());
        }
    }
    pieces
}

/// What was said around him in pieces of some sentences, from (id, record, when, text). A piece that is full does not change any
/// more.
pub fn heard<'a>(lines: impl IntoIterator<Item = (i64, &'a str, f64, &'a str)>) -> Pieces {
    let (mut pieces, mut places) = (Pieces::default(), HashMap::new());
    let (mut last, mut of) = (None, "");
    for (id, record, at, said) in lines {
        let grown = last.and_then(|place| pieces.0.get_mut(place)).filter(|(_, (_, piece)): &&mut (String, (f64, String))| {
            record == of && piece.chars().count().saturating_add(said.chars().count()) <= PIECE
        });
        match grown {
            Some((_, (_, piece))) => {
                piece.push('\n');
                piece.push_str(said);
            }
            None => {
                last = Some(set(&mut pieces, &mut places, format!("heard/{id}"), (at, said.to_owned())));
                of = record;
            }
        }
    }
    pieces
}

/// The pairs of letters of every word, a word of one letter as itself, and how often each stands there, in the order in
/// which they are first met.
pub fn pairs(said: &str) -> Vec<(String, u32)> {
    let mut found: Vec<(String, u32)> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    let lower = text::lower(said);
    let kind = |c: char| match c {
        '0'..='9' | 'a'..='z' => 1,
        '가'..='힣' => 2,
        _ => 0,
    };
    let mut rest = lower.as_str();
    while let Some(first) = rest.chars().next() {
        let of = kind(first);
        let end = rest.find(|c| kind(c) != of).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        rest = after;
        if of == 0 {
            continue;
        }
        let mut count = |pair: String| match places.get(&pair) {
            Some(&at) => {
                if let Some((_, seen)) = found.get_mut(at) {
                    *seen = seen.saturating_add(1);
                }
            }
            None => {
                places.insert(pair.clone(), found.len());
                found.push((pair, 1));
            }
        };
        if word.chars().nth(1).is_none() {
            count(word.to_owned());
        }
        for (one, next) in word.chars().zip(word.chars().skip(1)) {
            count([one, next].iter().collect());
        }
    }
    found
}

/// How well each text fits by its pairs of letters (BM25).
pub fn by_letters<'a>(question: &str, texts: impl IntoIterator<Item = &'a str>) -> Vec<f32> {
    let docs: Vec<HashMap<String, u32>> = texts.into_iter().map(|said| pairs(said).into_iter().collect()).collect();
    let sizes: Vec<f64> = docs.iter().map(|doc| doc.values().copied().map(f64::from).sum()).collect();
    let count = docs.len() as f64;
    let usual = (sizes.iter().sum::<f64>() / count.max(1.0)).max(1.0);
    let weights: Vec<(String, f64)> = pairs(question)
        .into_iter()
        .filter_map(|(pair, _)| {
            let seen = docs.iter().filter(|doc| doc.contains_key(&pair)).count() as f64;
            (seen > 0.0).then(|| (pair, (1.0 + (count - seen + 0.5) / (seen + 0.5)).ln()))
        })
        .collect();
    let score = |(doc, size): (&HashMap<String, u32>, &f64)| {
        let parts = weights.iter().filter_map(|(pair, weight)| {
            let seen = f64::from(*doc.get(pair)?);
            Some(weight * seen * 2.2 / (seen + 0.3 + 0.9 * size / usual))
        });
        // Python's `sum` adds floats without losing what each step rounds off
        #[expect(clippy::cast_possible_truncation, reason = "the nearest f32, as numpy takes a float for its float32")]
        let score = num::sum(parts) as f32;
        score
    };
    docs.iter().zip(&sizes).map(score).collect()
}

/// The places of the scores that are numbers, the best first; among equals the earlier one.
#[must_use]
pub fn ranked(scores: &[f32]) -> Vec<usize> {
    let mut found: Vec<(usize, f32)> = scores.iter().copied().enumerate().filter(|(_, score)| score.is_finite()).collect();
    found.sort_by(|one, other| other.1.partial_cmp(&one.1).unwrap_or(Ordering::Equal));
    found.into_iter().map(|(place, _)| place).collect()
}

/// By this a piece that has changed is told from one that is read already: sixteen hex digits of its words.
#[must_use]
pub fn mark(words: &str) -> String {
    Sha1::digest(words.as_bytes()).iter().take(8).map(|byte| format!("{byte:02x}")).collect()
}

/// What a piece is, told by its key.
#[must_use]
pub fn what(key: &str) -> &'static str {
    match key.split('/').next() {
        Some("fact") => "보스에 대해 아는 것",
        Some("talk") => "보스와 벨로디가 나눈 말",
        Some("heard") => "보스 곁에서 오간 말",
        _ => "그때의 요약",
    }
}

/// Takes the form of the minutes off their words.
pub struct Minutes(Re);

impl Minutes {
    pub fn load() -> Result<Self, String> {
        let form = r#""(?:title|overview|points|details|topic|text|next)":|[\[\]{}"]"#;
        Re::new(form, Flags::EMPTY).map(Self).map_err(|wrong| wrong.to_string())
    }

    /// The words of the minutes without their form.
    pub fn plain(&self, summary: &str) -> Result<String, ReError> {
        Ok(text::split(&self.0.sub(" ", summary)?).join(" "))
    }

    /// The piece of the minutes of a record.
    pub fn notes(&self, title: &str, summary: &str) -> Result<String, ReError> {
        Ok(format!("{title}\n{}", self.plain(summary)?).chars().take(1600).collect())
    }
}

/// The piece of a fact about him.
pub fn fact(key: &str, value: &str, evidence: &str) -> String {
    let why = if evidence.is_empty() { String::new() } else { format!(" ({evidence})") };
    format!("{key}: {value}{why}")
}

/// What is told of `ranked`, the keys of the pieces, the best first: the first `most`, and then the facts about him that come
/// closest, which are short and which much talk about the same would hide.
pub fn told<'a>(ranked: &[&'a str], most: usize) -> Vec<&'a str> {
    let facts = ranked.iter().filter(|key| key.starts_with("fact/")).take(FACTS);
    let mut out: Vec<&str> = Vec::new();
    for key in ranked.iter().take(most).chain(facts) {
        if !out.contains(key) {
            out.push(key);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Minutes, fact, told};

    // These work on what comes out of the stores and the senses, which no case can hand to Python.
    #[test]
    fn facts_come_along_and_the_minutes_lose_their_form() {
        let ranked = ["talk/1", "talk/2", "fact/a", "fact/b", "fact/c", "fact/d"];
        assert_eq!(told(&ranked, 3), ["talk/1", "talk/2", "fact/a", "fact/b", "fact/c"]);
        assert_eq!(fact("이름", "현", ""), "이름: 현");
        assert_eq!(fact("이름", "현", "말함"), "이름: 현 (말함)");
        let notes = Minutes::load().ok().and_then(|minutes| minutes.notes("회의", r#"{"points": ["하나", "둘"]}"#).ok());
        assert_eq!(notes.as_deref(), Some("회의\n하나 , 둘"));
    }
}
