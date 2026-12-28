//! The words of a song out of what the store, the web, a model and the video itself answer. What asks them stands in
//! `velody_out::music::lyrics`.

use super::lyrics::{Line, Lyrics, Names, Version, agreed, agreement, from_reference, lyric, parse_lrc, plain_lines};
use super::names::{run_of, tokens};
use super::pick::{Unread, rows};
use crate::py::{re::ReError, text, value};
use serde_json::Value;

/// Fewer are a snippet, not the words of a song.
const WEB_LINES: usize = 4;
/// Of their text two versions of the same words have in common.
const AGREE: f64 = 0.7;
/// Languages of a video's own subtitles that are looked at.
const SUBTITLES: usize = 3;
const SEARCH_RESULTS: usize = 6;
const SEARCH_REFERENCE_MAX_CHARS: usize = 12000;

impl From<super::lyrics::Wrong> for Unread {
    fn from(_why: super::lyrics::Wrong) -> Self {
        Self
    }
}

fn version(by: &str, gap: f64, lines: Vec<Line>) -> Version {
    Version { by: by.to_owned(), gap, lines, copies: 1 }
}

fn untimed(lines: Vec<String>) -> Vec<Line> {
    lines.into_iter().map(|text| Line { t_ms: None, text }).collect()
}

/// `value or ""`, which has to be a text then.
fn text_or_nothing<'a>(of: &'a Value, key: &str) -> Result<&'a str, Unread> {
    value::some(of, key).map_or(Ok(""), |found| found.as_str().ok_or(Unread))
}

/// What one answer of the store (LRCLIB) holds for a recording of `duration_ms`; a song of another name than `names` is left out.
pub fn stored(reply: &Value, duration_ms: f64, names: &Names) -> Result<Vec<Version>, Unread> {
    let items = reply.as_array().map_or(std::slice::from_ref(reply), Vec::as_slice);
    let mut found = Vec::new();
    for item in items {
        if !item.is_object() {
            continue;
        }
        if !names.is_empty()
            && let Some(name) = value::some(item, "trackName")
            && run_of(&tokens(name.as_str().ok_or(Unread)?)?, names).is_none()
        {
            continue;
        }
        let gap = match item.get("duration").and_then(value::number) {
            Some(length) if duration_ms != 0.0 => (length - duration_ms / 1000.0).abs(),
            _ => 0.0,
        };
        let mut lines = parse_lrc(text_or_nothing(item, "syncedLyrics")?)?;
        if lines.is_empty() {
            lines = untimed(plain_lines(text_or_nothing(item, "plainLyrics")?)?);
        }
        if !lines.is_empty() {
            found.push(version("LRCLIB", gap, lines));
        }
    }
    Ok(found)
}

/// The excerpts of the pages that the web search found, as one text; `None` for an answer that holds none.
pub fn reference(found: &Value) -> Option<String> {
    let found = found.as_object().filter(|found| !found.contains_key("error"))?;
    let result = found.get("result")?.as_object()?;
    if result.get("isError").is_some_and(value::truthy) {
        return None;
    }
    let first = result.get("content")?.as_array()?.first()?.as_object()?;
    let payload: Value = serde_json::from_str(&value::str_or(first.get("text"), "")).ok()?;
    let pages = payload.as_object()?.get("results")?.as_array()?;
    let mut parts = Vec::new();
    for page in pages.iter().take(SEARCH_RESULTS).filter(|page| page.is_object()) {
        let said = |key| text::strip(&value::str_or(page.get(key), "")).to_owned();
        let excerpts = match page.get("excerpts") {
            Some(Value::Array(excerpts)) => excerpts.iter().map(value::str).collect::<Vec<_>>().join("\n"),
            other => value::str_or(other, ""),
        };
        let chunk: Vec<String> =
            [said("title"), said("url"), text::strip(&excerpts).to_owned()].into_iter().filter(|s| !s.is_empty()).collect();
        if !chunk.is_empty() {
            parts.push(chunk.join("\n"));
        }
    }
    Some(parts.join("\n\n").chars().take(SEARCH_REFERENCE_MAX_CHARS).collect())
}

/// The lines in what a model was asked to take out of web pages: `{"lines": [...]}`.
pub fn lines_read(answer: &str) -> Result<Vec<String>, Unread> {
    let answer: Value = serde_json::from_str(answer).map_err(|_why| Unread)?;
    let lines = answer.as_object().and_then(|answer| answer.get("lines")).ok_or(Unread)?;
    let mut kept = Vec::new();
    for item in lines.as_array().map_or(&[][..], Vec::as_slice) {
        let line = lyric(item.as_str().ok_or(Unread)?)?;
        if !line.is_empty() {
            kept.push(line);
        }
    }
    Ok(kept)
}

/// What the web's pages, or a model reading them, have as versions.
pub fn from_web(texts: Vec<Vec<String>>) -> Vec<Version> {
    texts.into_iter().map(|lines| version("the web", 0.0, untimed(lines))).collect()
}

/// The words that stand under a video.
pub fn under_video(info: &Value) -> Result<Vec<Version>, Unread> {
    if !info.is_object() {
        return Err(Unread);
    }
    Ok(from_reference(text_or_nothing(info, "description")?, &Names::new())?
        .into_iter()
        .map(|lines| version("the video", 0.0, untimed(lines)))
        .collect())
}

/// The subtitles that somebody has written for a video, those of its own language and of Korean, Japanese and English first; never
/// automatic ones. Each is a list of the forms it can be had in.
pub fn subtitled(info: &Value) -> Result<Vec<&Value>, Unread> {
    let Some(subtitles) = value::some(info, "subtitles") else {
        return Ok(Vec::new());
    };
    let language = info.get("language").and_then(Value::as_str);
    let mut tongues: Vec<(&String, &Value)> = subtitles.as_object().ok_or(Unread)?.iter().filter(|(t, _)| *t != "live_chat").collect();
    tongues.sort_by_key(|(tongue, _)| {
        let start = text::slice_chars(tongue, None, Some(2));
        (Some(tongue.as_str()) != language, !["ko", "ja", "en"].contains(&start.as_str()))
    });
    Ok(tongues.into_iter().take(SUBTITLES).map(|(_, kinds)| kinds).collect())
}

/// Where a subtitle can be had as `json3`.
pub fn json3(kinds: &Value) -> Result<Option<&str>, Unread> {
    for kind in rows(kinds)? {
        if kind.as_object().ok_or(Unread)?.get("ext").and_then(Value::as_str) == Some("json3") {
            let url = kind.get("url").ok_or(Unread)?;
            return if value::truthy(url) { url.as_str().map(Some).ok_or(Unread) } else { Ok(None) };
        }
    }
    Ok(None)
}

/// The version that a `json3` subtitle is, when there is enough of it. One whose times are not whole numbers is left out: the
/// Python only fell over such words later, when they were shown.
pub fn subtitles(reply: &Value) -> Result<Option<Version>, Unread> {
    let events = match reply {
        reply if !value::truthy(reply) => &[][..],
        Value::Object(reply) => reply.get("events").map_or(Ok(&[][..]), rows)?,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => return Err(Unread),
    };
    let mut lines = Vec::new();
    for event in events {
        if !event.is_object() {
            return Err(Unread);
        }
        let parts = value::some(event, "segs").map_or(Ok(&[][..]), rows)?;
        let mut said = String::new();
        for part in parts {
            if let Some(part) = part.as_object().ok_or(Unread)?.get("utf8") {
                said.push_str(part.as_str().ok_or(Unread)?);
            }
        }
        for row in text::splitlines(&said) {
            let line = lyric(&row)?;
            if !line.is_empty() {
                let Some(at) = event.get("tStartMs").ok_or(Unread)?.as_i64() else {
                    return Ok(None);
                };
                lines.push(Line { t_ms: Some(at.into()), text: line });
            }
        }
    }
    Ok((lines.len() >= WEB_LINES).then(|| version("its subtitles", 0.0, lines)))
}

/// What is worth trying for a recording of which `wrong` is not what is sung. `doubted`: words of one hand that the ear refused
/// only by its stricter bar; of these, what two hands have written alike comes too. The video's own words come first.
pub fn others(found: Vec<Version>, wrong: Vec<Vec<Line>>, doubted: Vec<Vec<Line>>) -> Result<Vec<Lyrics>, ReError> {
    let unnamed = |all: Vec<Vec<Line>>| all.into_iter().filter(|lines| !lines.is_empty()).map(|l| version("", 0.0, l)).collect::<Vec<_>>();
    let (known, doubted) = (unnamed(wrong), unnamed(doubted));
    let mut others: Vec<Lyrics> = agreed(found)?
        .into_iter()
        .filter(|words| {
            let mine = version("", 0.0, words.lines.clone());
            let like = |old: &[Version]| old.iter().any(|old| agreement(&mine, old) >= AGREE);
            !like(&known) && (words.check.confirmed || !like(&doubted))
        })
        .collect();
    others.sort_by_key(|words| {
        !words.check.by.iter().any(|by| {
            let by = by.split_once(" x").map_or(by.as_str(), |(name, _)| name);
            by == "the video" || by == "its subtitles"
        })
    });
    Ok(others)
}
