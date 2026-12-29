//! The world a song already has for those who know it, from `backend/stage/song_concept.py`: which search results are the song,
//! and what of the sheet that a model writes about it can be used. Looking up, pictures and models stay out.

use crate::music::names as music;
use crate::py::{
    re::{Flags, Re, ReError},
    text,
};
use crate::song_styles::GENRES;
use serde::{Deserialize, Serialize, Serializer};
use sha1::{Digest, Sha1};
use std::sync::LazyLock;

pub mod course;
pub mod sheet;
pub mod sources;

type Result<T, E = ReError> = std::result::Result<T, E>;

macro_rules! pattern {
    ($pattern:expr, $flags:expr) => {{
        static PATTERN: LazyLock<Result<Re>> = LazyLock::new(|| Re::new($pattern, $flags));
        PATTERN.as_ref().map_err(Clone::clone)?
    }};
}

// ---------------------------------------------------------------- where a song has pictures

/// Somebody else's version, by its name or its singer's.
pub fn covered(name: &str, by: &str) -> Result<bool> {
    let covered = pattern!(r"\bcover|tribute|karaoke|커버|노래방|\bmr\b", Flags::IGNORECASE);
    Ok(covered.search(&format!("{name} {by}"))?.is_some())
}

/// 2: this song by this artist; 1: by one whose name is written in another script; 0: another song, or somebody else's version.
pub fn sure(name: &str, by: &str, title: &str, artist: &str) -> Result<u8> {
    if covered(name, by)? {
        return Ok(0);
    }
    Ok(music::fits(name, by, title, artist)?.unwrap_or(0))
}

/// A search result.
#[derive(Deserialize)]
pub struct Video {
    pub title: String,
    #[serde(default)]
    pub channel: Option<String>,
    /// Seconds.
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub view_count: Option<i64>,
}

/// Whether the artist or the label has put it there, and not somebody who liked the song.
pub fn published(video: &Video, artist: &str) -> Result<bool> {
    let channel = music::bare(video.channel.as_deref().unwrap_or_default())?;
    if music::called(artist)?.iter().any(|name| channel.contains(name)) {
        return Ok(true);
    }
    Ok(pattern!(r"official|^\[(?:MV|M/V)\]", Flags::IGNORECASE).search(&video.title)?.is_some())
}

/// Words that make a video something else than the one made for the song: lyrics, a stage, somebody's version.
pub fn other_video(title: &str) -> Result<bool> {
    let other = pattern!(
        r"가사|lyric|\blive\b|방송|performance|reaction|리액션|teaser|티저|behind|practice|\bai\b|remix|\bver\b|version|버전|orchestra|sped up|slowed|直拍|직캠",
        Flags::IGNORECASE
    );
    Ok(other.search(title)?.is_some())
}

/// Where the video the song was made for stands among search results; else the one of the song that most people have seen.
pub fn official(videos: &[Video], title: &str, artist: &str) -> Result<Option<usize>> {
    let its_own = pattern!(r"\bm/?v\b|music video|official video|뮤직비디오|ミュージックビデオ", Flags::IGNORECASE);
    let mut best = None;
    for (at, v) in videos.iter().enumerate() {
        if v.duration.unwrap_or_default() >= 900.0 || sure(&v.title, v.channel.as_deref().unwrap_or_default(), title, artist)? == 0 {
            continue;
        }
        let worth = (!other_video(&v.title)?, published(v, artist)?, its_own.search(&v.title)?.is_some(), v.view_count.unwrap_or_default());
        if best.is_none_or(|(most, _)| worth > most) {
            best = Some((worth, at));
        }
    }
    Ok(best.map(|(_, at)| at))
}

/// The song, whichever upload of it is played: the name of its files.
pub fn named(id: &str, title: &str, artist: &str) -> Result<String> {
    let name = music::bare(&format!("{} {artist}", music::clean_title(title)?))?;
    let digest = Sha1::digest(if name.is_empty() { id } else { &name });
    Ok(digest.iter().take(6).map(|byte| format!("{byte:02x}")).collect())
}

/// At most `n` things from all over a row.
pub fn evenly<T>(things: &[T], n: usize) -> Vec<&T> {
    if things.len() <= n {
        return things.iter().collect();
    }
    let place = |i: usize| i.checked_mul(2)?.checked_add(1)?.checked_mul(things.len())?.checked_div(n.checked_mul(2)?);
    (0..n).filter_map(|i| things.get(place(i)?)).collect()
}

// ---------------------------------------------------------------- what was found

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Song,
    Album,
    Artist,
    Video,
}

/// A picture that was found.
#[derive(Deserialize)]
pub struct Seen {
    pub kind: Kind,
    pub source: String,
}

#[derive(Deserialize)]
pub struct Evidence {
    pub pictures: Vec<Seen>,
    /// The song is on no album.
    pub single: bool,
    /// Words with which the artist was looked for.
    pub tried: Vec<String>,
}

impl Evidence {
    /// For song, album and artist: where a picture was found, or that there is none.
    pub fn report(&self) -> String {
        report(self.pictures.iter().map(|p| (p.kind, p.source.as_str())), self.single, &self.tried)
    }
}

/// `Evidence.report` of pictures, each with its kind and where it was found.
pub fn report<'a>(pictures: impl Iterator<Item = (Kind, &'a str)> + Clone, single: bool, tried: &[String]) -> String {
    let of = |kind| {
        let mut places: Vec<&str> = Vec::new();
        for (_, source) in pictures.clone().filter(|p| p.0 == kind) {
            if !places.contains(&source) {
                places.push(source);
            }
        }
        places.join(", ")
    };
    let nowhere = "not found in Apple's shops and Genius";
    let has = |kind| pictures.clone().any(|p| p.0 == kind);
    let or = |place: String, nothing: &str| if place.is_empty() { nothing.to_owned() } else { place };
    let song = if !has(Kind::Song) && has(Kind::Album) {
        "no cover of its own, that of the album stands for it".to_owned()
    } else {
        or(of(Kind::Song), nowhere)
    };
    let album = or(of(Kind::Album), if single { "on no album" } else { nowhere });
    let words = format!("not found, tried {}", tried.join(" / "));
    let artist = or(of(Kind::Artist), if tried.is_empty() { nowhere } else { &words });
    format!("song: {song}; album: {album}; artist: {artist}")
}

// ---------------------------------------------------------------- the sheet

/// The lines of a sheet, in the order in which they were written.
#[derive(Default)]
pub struct Sheet(Vec<(String, String)>);

impl Sheet {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, value)| value.as_str())
    }
    fn set(&mut self, key: &str, value: String) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some((_, old)) => *old = value,
            None => self.0.push((key.to_owned(), value)),
        }
    }
    /// Whether a painter can begin with it.
    pub fn usable(&self) -> bool {
        sheet::usable(|key| self.get(key))
    }
}
impl FromIterator<(String, String)> for Sheet {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(lines: I) -> Self {
        Self(lines.into_iter().collect())
    }
}
impl Serialize for Sheet {
    fn serialize<S: Serializer>(&self, out: S) -> std::result::Result<S::Ok, S::Error> {
        out.collect_map(self.0.iter().map(|(key, value)| (key, value)))
    }
}

/// The lines a model is asked for.
static KEYS: LazyLock<Vec<&str>> = LazyLock::new(|| {
    [include_str!("song_concept/look.txt"), include_str!("song_concept/meaning.txt")]
        .into_iter()
        .flat_map(str::lines)
        .filter_map(|line| line.split_once(':'))
        .map(|(key, _)| key)
        .filter(|key| !key.is_empty() && key.bytes().all(|c| c.is_ascii_uppercase()))
        .collect()
});

/// The lines of the sheet that are complete and usable.
pub fn read_sheet(written: &str) -> Result<Sheet> {
    let mut sheet = Sheet::default();
    for m in pattern!(r"^\W*([A-Z]+)\W*:\W*?[ *]*(.+)$", Flags::MULTILINE).finditer(written)? {
        if let (Some(key), Some(said)) = (m.group(1), m.group(2))
            && KEYS.contains(&key)
        {
            sheet.set(key, english(said)?);
        }
    }
    let colours = |key| -> Result<Vec<String>> {
        music::findall(pattern!(r"#[0-9a-fA-F]{6}\b", Flags::EMPTY), sheet.get(key).unwrap_or_default(), 0)
    };
    let (palette, ink) = (colours("PALETTE")?, colours("INK")?);
    sheet.set("PALETTE", palette.into_iter().take(5).collect::<Vec<_>>().join(" "));
    sheet.set("INK", ink.into_iter().next().unwrap_or_default());
    let genre = text::lower(sheet.get("GENRE").unwrap_or_default().split(' ').next().unwrap_or_default());
    sheet.0.retain(|(key, _)| key != "GENRE");
    if GENRES.iter().any(|known| known.name == genre) {
        sheet.set("GENRE", genre);
    }
    sheet.0.retain(|(_, value)| !value.is_empty() && text::lower(value) != "none");
    Ok(sheet)
}

/// What is left of a text without the letters of other scripts: the painter reads English.
pub fn english(words: &str) -> Result<String> {
    let latin = pattern!(r"[^\x00-\u024f\u2010-\u2026]+", Flags::EMPTY).sub(" ", words)?;
    let close = pattern!(r"\s+(?=[,.;:)]|$)|(\s)\s+", Flags::EMPTY).sub(r"\1", &latin)?;
    Ok(text::strip_of(&close, " ,;:").to_owned())
}

/// A description without anybody's sex or age: the members of a group may be minors, and nobody is asked for it. A person is a
/// small figure far away. Empty when nothing English is left of it.
pub fn decent(words: &str) -> Result<String> {
    let age = pattern!(
        r",?\s*\b(?:teenaged?|teens?|under-?age|(?:aged?|about|around)\s+\d+(?:\s*(?:to|-|–)\s*\d+)?|\d+[- ]years?[- ]old|in (?:her|his|their) (?:early |late )?\w+(?:teens|ties))\b",
        Flags::IGNORECASE
    );
    let person = pattern!(
        r"\b(?:(?:young|little|teenage|korean|japanese|asian|slim|pretty|\w+teen|\d+)[- ])*(?:girl|boy|woman|women|man|men|lady|child|children|kid|teenager|member|idol)s?\b(?!['’])",
        Flags::IGNORECASE
    );
    let words = person.sub("small distant fully dressed figure", &age.sub("", &english(words)?)?)?;
    Ok(if words.bytes().any(|c| c.is_ascii_alphabetic()) { words } else { String::new() })
}
