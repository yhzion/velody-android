//! The songs: what his words name of one, what "again" plays, what is meant of a song's screen.

use super::{Patterns, Wrong, refused};
use crate::answer::{Turn, claims::Button, claims::claims_done, reader::Json, reader::raw_decode};
use crate::handover::alike;
use crate::music::{names::called, names::without_noise, search::named_alike};
use crate::py::{re::ReError, text};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::BTreeSet;

const WISH_WORDS: usize = 16; // more than these name no song without a doubt
const WISH_CHARS: usize = 120;
/// What she says when the screen of a song is as it was at first.
pub const AS_AT_FIRST: &str = "네, 노래 화면을 처음처럼 돌려놨어요.";
/// So long after its last note "다시 틀어 줘" still means the song that has ended.
const AGAIN_S: f64 = 300.0;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Video {
    #[serde(default)]
    pub title: String,
}

/// A song as much as these rules read it.
#[derive(Clone, Debug, Deserialize)]
pub struct Track {
    pub title: String,
    pub artist: Option<String>,
    pub video: Option<Video>,
}

/// The words of his that are `title`, and those beside it that tell something; ("", ...) when he has not said it. What
/// only sounds like it may be another song ("봄밤" is not "봄봄봄"): that is for the mind to tell.
///
/// # Errors
/// When a pattern fails.
pub fn title_in(patterns: &Patterns, words: &str, title: &str) -> Result<(String, Vec<String>), ReError> {
    let plain = patterns.marks.sub(" ", words)?;
    let said = text::split(&plain);
    let wanted = called(title)?;
    let beside: Vec<bool> = said.iter().map(|word| Patterns::full(&patterns.beside, word)).collect::<Result<_, _>>()?;
    let others = |from: usize, to: usize| -> Vec<String> {
        let kept = said.iter().zip(&beside).enumerate().filter(|(n, (_, beside))| !**beside && (*n < from || *n >= to));
        kept.map(|(_, (word, _))| (*word).to_owned()).collect()
    };
    let is_it = |one: &str| -> Result<bool, ReError> { Ok(!called(one)?.is_disjoint(&wanted)) };
    for long in 1..=said.len().min(8) {
        for (start, run) in said.windows(long).enumerate() {
            let whole = run.join(" ");
            let name = patterns.object_particle.sub("", &whole)?;
            let found = if is_it(&whole)? {
                whole
            } else if is_it(&name)? {
                name
            } else {
                continue;
            };
            let end = start.saturating_add(long);
            if !found.is_empty() && !beside.get(start..end).unwrap_or_default().iter().all(|beside| *beside) {
                return Ok((found, others(start, end)));
            }
        }
    }
    Ok((String::new(), others(0, 0)))
}

/// The name of the singer of `track` that recognition may have written as `word`: 리센느 for 리션르. What the video calls
/// itself has it in Korean, too.
///
/// # Errors
/// When a pattern fails.
pub fn heard_as(patterns: &Patterns, word: &str, track: &Track) -> Result<String, Wrong> {
    let word = patterns.particle.sub("", word)?;
    let artist = patterns.artist_parts.split(track.artist.as_deref().unwrap_or_default())?;
    let video = without_noise(track.video.as_ref().map_or("", |video| &video.title))?;
    let mut names: Vec<(bool, String)> = Vec::new();
    let found = patterns.word.finditer(&video)?;
    for name in artist.into_iter().flatten().chain(found.iter().filter_map(|m| m.group(0).map(str::to_owned))) {
        names.push((!Patterns::hit(&patterns.korean, &name)?, name)); // she says it as he does
    }
    names.sort_by_key(|(foreign, _)| *foreign);
    let lower = text::lower(&word);
    for (_, name) in names {
        if !name.is_empty() && (alike(&lower, &text::lower(&name)) || named_alike(&name, &word)? != 0.0) {
            return Ok(name);
        }
    }
    Ok(String::new())
}

/// How she calls the song when `words` ask for `track`, by its title and nothing beside it but its singer: then nobody
/// needs to look at it again. Else "".
///
/// # Errors
/// When a pattern fails.
pub fn clear_wish(patterns: &Patterns, words: &str, track: &Track) -> Result<String, Wrong> {
    if text::split(words).len() > WISH_WORDS || Patterns::hit(&patterns.only, words)? || !patterns.answer.phrases.requests(words) {
        return Ok(String::new());
    }
    let (said, beside) = title_in(patterns, words, &track.title)?;
    let artist = track.artist.as_deref().unwrap_or_default();
    let mut names = Vec::with_capacity(beside.len());
    for word in &beside {
        names.push(heard_as(patterns, word, track)?);
    }
    if said.is_empty() || names.iter().any(String::is_empty) && called(&beside.join(" "))?.is_disjoint(&called(artist)?) {
        return Ok(String::new());
    }
    let mut all: Vec<String> = patterns.bracket_parts.split(artist)?.into_iter().flatten().chain(names).collect();
    all.retain(|name| !name.is_empty());
    let mut singer = all.first().map(String::as_str).unwrap_or_default();
    for name in &all {
        if Patterns::hit(&patterns.korean, name)? {
            singer = name;
            break;
        }
    }
    Ok(if singer.is_empty() { said } else { format!("{singer}의 {said}") })
}

/// Whether his words name the song.
///
/// # Errors
/// When a pattern fails.
pub fn names(patterns: &Patterns, words: &str, title: &str) -> Result<bool, ReError> {
    Ok(!title_in(patterns, words, title)?.0.is_empty())
}

/// The singer or song that `query` names, without the order to play it.
///
/// # Errors
/// When the pattern fails.
pub fn without_verb(patterns: &Patterns, query: &str) -> Result<String, ReError> {
    Ok(text::strip(&patterns.verb.sub("", query)?).to_owned())
}

/// Whether he wants to hear which songs there are, not only the songs.
///
/// # Errors
/// When the pattern fails.
pub fn asks_which(patterns: &Patterns, words: &str) -> Result<bool, ReError> {
    Patterns::hit(&patterns.which, words)
}

/// Whether his words name no song and no singer, only that he wants to hear one.
///
/// # Errors
/// When the pattern fails.
pub fn any_song(patterns: &Patterns, words: &str) -> Result<bool, ReError> {
    Patterns::full(&patterns.any_song, words)
}

/// What stands before the songs in a pick that is still being written, and the songs that are complete.
///
/// # Errors
/// When a pattern fails.
pub fn picked(patterns: &Patterns, written: &str) -> Result<(Json, Vec<Json>), ReError> {
    let nothing = || (Json::Object(Vec::new()), Vec::new());
    let Some((start, end)) = patterns.songs.search(written)?.and_then(|m| m.byte_span(0)) else { return Ok(nothing()) };
    let head = written.find('{').and_then(|brace| written.get(brace..start)).unwrap_or_default();
    let head = format!("{}}}", text::rstrip_of(head, ", \r\n\t"));
    // `json.loads`: the object and nothing behind it
    let Some((object @ Json::Object(_), long)) = raw_decode(&head, true) else { return Ok(nothing()) };
    if !head.get(long..).is_some_and(|rest| rest.trim_start_matches([' ', '\n', '\r', '\t']).is_empty()) {
        return Ok(nothing());
    }
    let mut found = Vec::new();
    let mut at = end;
    while let Some(rest) = written.get(at..) {
        let Some((_, begins)) = patterns.next_song.search(rest)?.and_then(|m| m.byte_span(0)) else { break };
        let Some((song, long)) = rest.get(begins..).and_then(|song| raw_decode(song, true)) else { break };
        found.push(song);
        at = at.saturating_add(begins).saturating_add(long);
    }
    Ok(if found.is_empty() { nothing() } else { (object, found) })
}

/// The name of a song or a singer without what stands in brackets.
///
/// # Errors
/// When the pattern fails.
pub fn bare<'a>(patterns: &Patterns, name: &'a str) -> Result<Cow<'a, str>, ReError> {
    let cut = patterns.brackets.sub("", name)?;
    let cut = text::strip(&cut);
    Ok(if cut.is_empty() { Cow::Borrowed(name) } else { Cow::Owned(cut.to_owned()) })
}

/// "singer의 title", as she says which song.
#[must_use]
pub fn song_name(title: &str, artist: Option<&str>) -> String {
    let title = title.split_once(" - ").map_or(title, |(_, rest)| rest);
    let title: String = text::strip(title).chars().take(40).collect();
    let title = text::rstrip_of(&title, " ?!.");
    match artist.filter(|artist| !artist.is_empty()) {
        Some(artist) => format!("{artist}의 {title}"),
        None => title.to_owned(),
    }
}

/// The choice of one song among others: the singer tells apart two of the same name.
///
/// # Errors
/// When the pattern fails.
pub fn song_button(patterns: &Patterns, track: &Track) -> Result<Button, ReError> {
    let title = bare(patterns, &track.title)?;
    let artist = bare(patterns, track.artist.as_deref().unwrap_or_default())?;
    let label = format!("{artist} {title}");
    let label = text::strip(&label).chars().take(24).collect();
    Ok(Button { label, answer: format!("{} 틀어 줘", song_name(&title, Some(&artist))) })
}

/// Where in the playlist the song that plays or has just ended stands; `None` when none is known. `ids`: of its songs,
/// `None` for one that is still being looked for.
///
/// # Errors
/// [`Wrong::Missing`] when such a one stands before the song that plays, as in Python.
pub fn last_song(ids: &[Option<&str>], playing: Option<&str>, played_at: f64, now: f64) -> Result<Option<usize>, Wrong> {
    for (at, id) in ids.iter().enumerate() {
        if Some(id.ok_or(Wrong::Missing)?) == playing {
            return Ok((now - played_at <= AGAIN_S).then_some(at));
        }
    }
    Ok(None)
}

/// Whether his words are about another song than the last one, so that "again" is not for it.
///
/// # Errors
/// When the pattern fails.
pub fn another_one(patterns: &Patterns, heard: &str) -> Result<bool, ReError> {
    Patterns::hit(&patterns.not_this, heard)
}

/// Whether what the mind is about to do was asked of Velody. Over a song a remark reads like a wish about its screen.
pub enum Meant<'a> {
    Yes,
    /// Heard over a song, and no order: the ear is told "none".
    NotHers,
    /// The ear says, of these words that are to do this.
    AsTheEarSays {
        words: &'a str,
        does: &'static str,
    },
}

/// # Errors
/// When a pattern fails.
pub fn meant<'a>(patterns: &Patterns, turn: &'a Turn, raw: &Value) -> Result<Meant<'a>, ReError> {
    let music = turn.template == "music";
    let deed = raw.get("do").filter(|_| music).and_then(Value::as_str).unwrap_or_default();
    if deed == "again" && turn.overheard && !Patterns::full(&patterns.again, &patterns.norm(&turn.heard)?)? {
        return Ok(Meant::NotHers);
    }
    if !music || turn.part {
        return Ok(Meant::Yes);
    }
    let does = match deed {
        "wish" => "wish",
        "play" | "again" => "play",
        _ => "an order to the player",
    };
    Ok(Meant::AsTheEarSays { words: if turn.said.is_empty() { &turn.heard } else { &turn.said }, does })
}

/// What of a wish her sentence speaks of.
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub(super) enum Claim {
    Usual,
    Translation,
    Letters,
    Color,
    Text,
    Away,
}

/// `translation`: the Korean under foreign lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Translation {
    Shown(bool),
    Usual(Usual),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Usual {
    #[serde(rename = "usual")]
    Usual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Letters {
    Larger,
    Smaller,
    Usual,
}

/// How the screen of the song that plays should look: only what he wants changed is there.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wish {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translation: Option<Translation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub letters: Option<Letters>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usual: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub away: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub back: Option<Vec<String>>,
}

impl Wish {
    /// How many things of the screen it changes.
    pub(super) fn changes(&self) -> usize {
        [
            self.translation.is_some(),
            self.letters.is_some(),
            self.usual.is_some(),
            self.color.is_some(),
            self.text.is_some(),
            self.away.is_some(),
            self.back.is_some(),
        ]
        .into_iter()
        .filter(|there| *there)
        .count()
    }
}

/// Her sentence about the wish that has been carried out, or a plain one when hers claims more or something else.
///
/// # Errors
/// [`Wrong::NoWish`] for a wish of nothing.
pub fn as_done<'a>(patterns: &Patterns, wish: &Wish, say: &'a str) -> Result<Cow<'a, str>, Wrong> {
    let first = patterns.answer.first_sentence(say);
    let mut claims = BTreeSet::new();
    for (claim, told) in &patterns.claims {
        if Patterns::hit(told, &first)? {
            claims.insert(*claim);
        }
    }
    let usual = wish.usual == Some(true);
    let as_at_first = wish.translation == Some(Translation::Usual(Usual::Usual))
        || wish.letters == Some(Letters::Usual)
        || wish.color.as_deref() == Some("usual")
        || wish.text.as_deref() == Some("usual");
    let done = |claim: Claim| {
        usual
            || match claim {
                Claim::Usual => wish.usual.is_some() || as_at_first || wish.back.is_some(),
                Claim::Translation => wish.translation.is_some(),
                Claim::Letters => wish.letters.is_some(),
                Claim::Color => wish.color.is_some(),
                Claim::Text => wish.text.is_some(),
                Claim::Away => wish.away.is_some(),
            }
    };
    if !first.is_empty() && claims.into_iter().all(done) {
        let other_way = match wish.letters {
            Some(Letters::Larger) => Patterns::hit(&patterns.larger, &first)?,
            Some(Letters::Smaller) => Patterns::hit(&patterns.smaller, &first)?,
            _ => false,
        };
        if !other_way && !(wish.text.is_some() && claims_done(&patterns.answer, &first)?) {
            return Ok(Cow::Borrowed(say));
        }
    }
    if wish.changes() > 1 && wish.usual.is_none() {
        return Ok(Cow::Borrowed("네, 말씀하신 대로 바꿨어요."));
    }
    let told = if let Some(usual) = wish.usual {
        usual.then_some(AS_AT_FIRST).ok_or(Wrong::Missing)?
    } else if let Some(translation) = wish.translation {
        match translation {
            Translation::Shown(true) => "네, 번역도 보여 드릴게요.",
            Translation::Shown(false) => "네, 번역은 뺐어요.",
            Translation::Usual(_) => "네, 번역은 처음처럼 돌려놨어요.",
        }
    } else if let Some(letters) = wish.letters {
        match letters {
            Letters::Larger => "네, 글자를 키웠어요.",
            Letters::Smaller => "네, 글자를 줄였어요.",
            Letters::Usual => "네, 글자 크기를 원래대로 돌려놨어요.",
        }
    } else if wish.color.is_some() {
        "네, 글자 색을 바꿨어요."
    } else if wish.text.is_some() {
        "네, 다음 장면부터 그렇게 그려 볼게요."
    } else if wish.away.is_some() {
        "네, 이 노래가 나오는 동안 치워 둘게요."
    } else if wish.back.is_some() {
        "네, 다시 보여 드릴게요."
    } else {
        return Err(Wrong::NoWish);
    };
    Ok(Cow::Borrowed(told))
}

/// What of the screen's wish a model has written can be done; refused when nothing of it can, or no song plays.
///
/// # Errors
/// [`Wrong::Refused`] with what the mind is told.
pub fn wish(patterns: &Patterns, raw: &Map<String, Value>, playing: bool) -> Result<Wish, Wrong> {
    let hidden = |key| {
        let all = raw.get(key)?.as_array().filter(|all| !all.is_empty())?;
        all.iter().map(|what| what.as_str().filter(|what| ["velody", "letters"].contains(what)).map(str::to_owned)).collect()
    };
    let mut color = raw.get("color").and_then(Value::as_str);
    if let Some(written) = color
        && !Patterns::full(&patterns.color, written)?
    {
        color = None;
    }
    let wish = Wish {
        translation: raw.get("translation").and_then(|v| match v {
            Value::Bool(shown) => Some(Translation::Shown(*shown)),
            Value::String(word) if word == "usual" => Some(Translation::Usual(Usual::Usual)),
            _ => None,
        }),
        letters: raw.get("letters").and_then(Value::as_str).and_then(|word| match word {
            "larger" => Some(Letters::Larger),
            "smaller" => Some(Letters::Smaller),
            "usual" => Some(Letters::Usual),
            _ => None,
        }),
        usual: (raw.get("usual") == Some(&Value::Bool(true))).then_some(true),
        color: color.map(str::to_owned),
        text: raw
            .get("text")
            .and_then(Value::as_str)
            .map(text::strip)
            .filter(|t| !t.is_empty())
            .map(|t| t.chars().take(WISH_CHARS).collect()),
        away: hidden("away"),
        back: hidden("back"),
    };
    if wish.changes() == 0 {
        return Err(match cannot(raw) {
            Some(cannot) => Wrong::Refused(cannot),
            None => refused("노래 화면을 어떻게 바꿀지 적히지 않아서 할 수 없었다"),
        });
    }
    if !playing {
        return Err(refused("지금 나오는 노래가 없어서 바꿀 노래 화면이 없다"));
    }
    Ok(wish)
}

/// What the mind is told of a part of a wish that no deed of the stage does.
#[must_use]
pub fn cannot(raw: &Map<String, Value>) -> Option<String> {
    let cannot = raw.get("cannot").and_then(Value::as_str).map(text::strip).filter(|t| !t.is_empty())?;
    let cannot: String = cannot.chars().take(WISH_CHARS).collect();
    Some(format!("노래 화면에서 할 수 없는 일이다: {cannot}. 그것은 할 수 없다고 짧은 한 문장으로만 말한다"))
}

/// The tab of a line of the observer's brief, as "label / title".
///
/// # Errors
/// When the pattern fails.
pub fn tab_name(patterns: &Patterns, line: &str) -> Result<String, ReError> {
    patterns.tab_state.sub("", text::lstrip_of(line, "- "))
}
