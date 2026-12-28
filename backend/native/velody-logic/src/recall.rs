//! What of `backend/recall.py` needs no numbers library and no database: the pieces that are searched, made of the rows of the
//! stores, and which of the ranked ones are told. The words themselves are kept, not somebody's account of them.

use crate::py::re::{Flags, Re, ReError};
use crate::py::text;
use crate::streams::Ordered;
use std::collections::HashMap;

/// An answer so long after his words belongs to something else, in seconds.
const ANSWERED_S: f64 = 180.0;
/// Characters of what was said around him that are one piece.
const PIECE: usize = 420;
/// So many facts about him come along in any case.
pub const FACTS: usize = 3;

/// key -> (when, words), in the order they were found.
pub type Pieces = Ordered<String, (f64, String)>;

/// His words with the answer to them, from (id, when, who, text).
pub fn talks<'a>(turns: impl IntoIterator<Item = (i64, f64, &'a str, &'a str)>) -> Pieces {
    let mut pieces = Pieces::default();
    let (mut key, mut began) = (String::new(), 0.0);
    for (id, at, who, said) in turns {
        if who == "user" {
            (key, began) = (format!("talk/{id}"), at);
            pieces.insert(key.clone(), (at, format!("보스: {said}")));
        } else if who == "assistant" && !key.is_empty() && at - began < ANSWERED_S {
            let Some((_, piece)) = pieces.get(&key).filter(|(_, piece)| piece.chars().count() < 900) else {
                continue;
            };
            let longer = format!("{piece}\n벨로디: {said}").chars().take(1200).collect();
            pieces.insert(key.clone(), (began, longer));
        }
    }
    pieces
}

/// What was said around him in pieces of some sentences, from (id, record, when, text). A piece that is full does not change any
/// more.
pub fn heard<'a>(lines: impl IntoIterator<Item = (i64, &'a str, f64, &'a str)>) -> Pieces {
    let mut pieces = Pieces::default();
    let (mut key, mut of) = (String::new(), "");
    for (id, record, at, said) in lines {
        let grown = pieces
            .get(&key)
            .filter(|(_, piece)| !key.is_empty() && record == of && piece.chars().count().saturating_add(said.chars().count()) <= PIECE);
        match grown.map(|(at, piece)| (*at, format!("{piece}\n{said}"))) {
            Some(longer) => pieces.insert(key.clone(), longer),
            None => {
                (key, of) = (format!("heard/{id}"), record);
                pieces.insert(key.clone(), (at, said.to_owned()));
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
