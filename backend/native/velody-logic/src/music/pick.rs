//! Which songs are meant: out of what YouTube and the shop answer. What asks them stands in `velody_out::music::fetch`.

use super::names::{SAME_LENGTH_S, called, fits, run_of, scripts, tokens};
use super::search::{Entry, Thumbnail, Track, Wrong, fitting, named_alike, normalize_title};
use crate::py::{re::ReError, text, value};
use serde::Serialize;
use serde_json::{Number, Value};
use std::collections::{BTreeSet, HashSet};

/// An answer of a shape that the Python only fell over.
#[derive(Debug)]
pub struct Unread;
impl From<Wrong> for Unread {
    fn from(_why: Wrong) -> Self {
        Self
    }
}
impl From<ReError> for Unread {
    fn from(_why: ReError) -> Self {
        Self
    }
}

/// Whether these are YouTube's words to a computer it does not trust, "Sign in to confirm you're not a bot", with whatever
/// stands for the apostrophe.
pub fn is_refusal(said: &str) -> bool {
    const BEFORE: &str = "Sign in to confirm you";
    said.match_indices(BEFORE).any(|(at, _)| {
        let mut rest = said.get(at.saturating_add(BEFORE.len())..).unwrap_or_default().chars();
        rest.next().is_some_and(|c| c != '\n') && rest.as_str().starts_with("re not a bot")
    })
}

/// What is repeated of a failed yt-dlp that had his cookies: it quotes a line of a cookie file that it cannot read, so only
/// what it says of the video is kept.
pub fn without_cookies(said: &str) -> String {
    let told: Vec<String> = text::splitlines(said).into_iter().filter(|line| line.starts_with("ERROR: [")).collect();
    if told.is_empty() { "its words are not kept, they may quote the cookie file".to_owned() } else { told.join("\n") }
}

/// The entries of a list that yt-dlp prints as JSON; `None` when it is no JSON.
pub fn entries_of(raw: &str) -> Option<Vec<Value>> {
    let mut data: Value = serde_json::from_str(raw).ok()?;
    let entries = match &mut data {
        Value::Object(map) => map.remove("entries").unwrap_or_default(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => data,
    };
    Some(match entries {
        Value::Array(entries) => entries.into_iter().filter(Value::is_object).collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => Vec::new(),
    })
}

impl Entry {
    /// An entry read as loosely as the Python reads it: what counts as false is missing, anything else is its `str`.
    pub fn of(entry: &Value) -> Option<Self> {
        if !entry.is_object() {
            return None;
        }
        let words = |key| value::some(entry, key).map(value::str);
        let exact = |key: &str| entry.get(key).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            id: words("id"),
            title: words("title"),
            uploader: words("uploader"),
            channel: words("channel"),
            artist: words("artist"),
            duration: entry.get("duration").and_then(value::number),
            thumbnail: exact("thumbnail"),
            thumbnails: entry.get("thumbnails").and_then(Value::as_array).map(|items| {
                items.iter().map(|item| Thumbnail { url: item.get("url").and_then(Value::as_str).map(str::to_owned) }).collect()
            }),
        })
    }
}

/// The songs among what was found, the likeliest first.
pub fn ranked(entries: &[Value], limit: usize) -> Result<Vec<Track>, Unread> {
    let mut ranked = Vec::new();
    for entry in entries {
        let entry = Entry::of(entry).ok_or(Unread)?;
        let Some(track) = entry.track()? else {
            continue;
        };
        if entry.is_single_song()? {
            ranked.push((entry.rank()?, track));
        }
    }
    // stable: of two that are as good, the one found first stays first
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(ranked.into_iter().take(limit).map(|(_, track)| track).collect())
}

/// `count` songs for a mood out of all that the queries found: each song once, and each artist once while there are others.
pub fn varied(found: Vec<Track>, count: usize) -> Result<Vec<Track>, ReError> {
    let (mut ids, mut titles) = (HashSet::new(), HashSet::new());
    let mut unique = Vec::new();
    for track in found {
        if !ids.insert(track.id.clone()) {
            continue;
        }
        let mut key = normalize_title(&track.title)?;
        if key.is_empty() {
            track.id.clone_into(&mut key);
        }
        if titles.insert(key) {
            unique.push(track);
        }
    }
    let mut artists = HashSet::new();
    let (mut picked, mut others): (Vec<Track>, Vec<Track>) = (Vec::new(), Vec::new());
    for track in unique {
        if picked.len() < count && artists.insert(text::lower(&track.artist)) {
            picked.push(track);
        } else {
            others.push(track);
        }
    }
    let missing = count.saturating_sub(picked.len());
    picked.extend(others.into_iter().take(missing));
    Ok(picked)
}

/// A song of an album as the shop lists it.
#[derive(Clone, Debug, Serialize)]
pub struct AlbumSong {
    pub title: String,
    /// The singer as he has said it.
    pub artist: String,
    /// The singer as the shop writes it.
    pub by: String,
    /// Kept as the shop writes it: it goes out again.
    pub duration_ms: Number,
}

fn words<'a>(of: &'a Value, key: &str) -> Result<&'a str, Unread> {
    of.get(key).and_then(Value::as_str).ok_or(Unread)
}

/// What a `for` of Python walks over, where rows are wanted: a list, or nothing at all.
pub(super) fn rows(value: &Value) -> Result<&[Value], Unread> {
    match value {
        Value::Array(rows) => Ok(rows),
        Value::String(text) if text.is_empty() => Ok(&[]),
        Value::Object(map) if map.is_empty() => Ok(&[]),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => Err(Unread),
    }
}

/// `reply["results"]`
fn results(reply: &Value) -> Result<&Value, Unread> {
    reply.as_object().and_then(|reply| reply.get("results")).ok_or(Unread)
}

/// The name that comes most often, the first of equals, and how often.
fn most_common<'a>(names: impl Iterator<Item = &'a str>) -> (&'a str, usize) {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for name in names {
        match counts.iter_mut().find(|(known, _)| *known == name) {
            Some((_, times)) => *times = times.saturating_add(1),
            None => counts.push((name, 1)),
        }
    }
    counts.into_iter().fold(("", 0), |best, next| if next.1 > best.1 { next } else { best })
}

/// The albums of the singer in what the shop finds under the name; albums before singles.
pub fn albums_of<'a>(reply: &'a Value, singer: &str) -> Result<Vec<&'a Value>, Unread> {
    let found = results(reply)?;
    let found = if value::truthy(found) { rows(found)? } else { &[] };
    let (names, his) = (called(singer)?, scripts(singer));
    let mut others = Vec::new();
    for one in found {
        let by = words(one, "artistName")?;
        if scripts(by).is_disjoint(&his) {
            others.push(by);
        }
    }
    // A name in other letters is the singer's own when it comes most often; of the same letters it has to be the name.
    let (most, times) = most_common(others.into_iter());
    let mut ours = Vec::new();
    for one in found {
        let by = words(one, "artistName")?;
        if !called(by)?.is_disjoint(&names) || by == most && (times > 1 || found.len() == 1) {
            let tracks = one.get("trackCount").and_then(value::number).ok_or(Unread)?;
            ours.push((tracks < 4.0, one)); // a single is often called like its album
        }
    }
    ours.sort_by_key(|(single, _)| *single);
    Ok(ours.into_iter().map(|(_, one)| one).collect())
}

/// Which of the albums is called like `title`; `None` when none is.
pub fn album_called(albums: &[&Value], title: &str) -> Result<Option<usize>, Unread> {
    let mut best: Option<(f64, usize)> = None;
    for (at, one) in albums.iter().enumerate() {
        let alike = named_alike(title, words(one, "collectionName")?)?;
        if best.is_none_or(|(most, _)| alike > most) {
            best = Some((alike, at));
        }
    }
    Ok(best.filter(|(alike, _)| *alike != 0.0).map(|(_, at)| at))
}

/// The albums as they are offered to the one who chooses among them.
pub fn album_names(albums: &[&Value]) -> Result<Vec<String>, Unread> {
    albums
        .iter()
        .map(|one| {
            let year = text::slice_chars(words(one, "releaseDate")?, None, Some(4));
            let tracks = one.get("trackCount").map(value::str).ok_or(Unread)?;
            Ok(format!("{} ({year}, {tracks} songs)", words(one, "collectionName")?))
        })
        .collect()
}

/// The songs of an album in their order.
pub fn album_songs(reply: &Value, singer: &str) -> Result<Vec<AlbumSong>, Unread> {
    let listed = rows(results(reply)?)?;
    let mut songs = Vec::new();
    for one in listed {
        if one.as_object().ok_or(Unread)?.get("kind").and_then(Value::as_str) != Some("song") {
            continue;
        }
        let place = |key, else_| one.get(key).map_or(Ok(else_), |at| value::number(at).ok_or(Unread));
        songs.push(((place("discNumber", 1.0)?, place("trackNumber", 0.0)?), one));
    }
    songs.sort_by(|a, b| a.0.0.total_cmp(&b.0.0).then(a.0.1.total_cmp(&b.0.1)));
    songs
        .into_iter()
        .map(|(_, one)| {
            let duration_ms = match one.get("trackTimeMillis") {
                Some(Value::Number(millis)) => millis.clone(),
                Some(_) => return Err(Unread),
                None => Number::from(0),
            };
            Ok(AlbumSong {
                title: words(one, "trackName")?.to_owned(),
                artist: singer.to_owned(),
                by: words(one, "artistName")?.to_owned(),
                duration_ms,
            })
        })
        .collect()
}

fn best_of(videos: &[&Track], title: &str, artist: &str, by_anyone: bool) -> Result<Option<usize>, ReError> {
    fitting(videos.iter().map(|video| (video.title.as_str(), video.artist.as_str())), title, artist, by_anyone, false)
}

fn tracks<'a>(known: &[(usize, &'a Track)]) -> Vec<&'a Track> {
    known.iter().map(|(_, video)| *video).collect()
}

/// The upload of one song of an album: the one as long as on the record, whoever has put it there.
pub fn recording_of(videos: &[Track], song: &AlbumSong) -> Result<Option<usize>, ReError> {
    let mut known = Vec::new();
    for (at, video) in videos.iter().enumerate() {
        if fits(&video.title, &video.artist, &song.title, &song.artist)?.is_some()
            || fits(&video.title, &video.artist, &song.title, &song.by)?.is_some()
        {
            known.push((at, video));
        }
    }
    let place = |known: &[(usize, &Track)], at: Option<usize>| at.and_then(|at| known.get(at)).map(|(at, _)| *at);
    let length = song.duration_ms.as_f64().unwrap_or_default();
    if length != 0.0 {
        let exact: Vec<(usize, &Track)> =
            known.iter().filter(|(_, video)| (video.duration_ms as f64 - length).abs() <= SAME_LENGTH_S * 1000.0).copied().collect();
        if let Some(&(first, _)) = exact.first() {
            return Ok(Some(place(&exact, best_of(&tracks(&exact), &song.title, &song.artist, true)?).unwrap_or(first)));
        }
    }
    let videos = tracks(&known);
    let at = match best_of(&videos, &song.title, &song.artist, false)? {
        Some(at) => Some(at),
        None => best_of(&videos, &song.title, &song.by, false)?,
    };
    Ok(place(&known, at))
}

/// What the singer has under the name of an album nobody has a list of: songs in the singer's own channel, or with both names in
/// the title.
pub fn under_the_name(videos: Vec<Track>, singer: &str, title: &str) -> Result<Vec<Track>, ReError> {
    let (names, wanted, his): (BTreeSet<String>, _, _) = (called(singer)?, called(title)?, scripts(singer));
    let (channel, times) = most_common(videos.iter().filter(|video| scripts(&video.artist).is_disjoint(&his)).map(|v| v.artist.as_str()));
    let channel = channel.to_owned();
    let mut kept = Vec::new();
    for video in videos {
        let own = !called(&video.artist)?.is_disjoint(&names) || video.artist == channel && times > 2; // in other letters
        let both = || -> Result<bool, ReError> {
            let said = tokens(&video.title)?;
            Ok(run_of(&said, &names).is_some() && run_of(&said, &wanted).is_some())
        };
        if own || both()? {
            kept.push(video);
        }
    }
    Ok(kept)
}
