//! Which of the videos that YouTube finds are songs, and how well each will do.

use super::names::{called, fits, run_of, tokens};
use crate::py::{
    diff,
    num::{self, NumError},
    re::{Flags, Re, ReError},
    text,
};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

type Result<T, E = ReError> = std::result::Result<T, E>;

const MAX_SONG_SECONDS: f64 = 600.0;

macro_rules! pattern {
    ($pattern:expr, $flags:expr) => {{
        static PATTERN: LazyLock<Result<Re>> = LazyLock::new(|| Re::new($pattern, $flags));
        PATTERN.as_ref().map_err(Clone::clone)?
    }};
}
pub(super) use pattern;

/// A search result, as yt-dlp tells it.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub id: Option<String>,
    pub title: Option<String>,
    pub uploader: Option<String>,
    pub channel: Option<String>,
    pub artist: Option<String>,
    /// Seconds.
    pub duration: Option<f64>,
    pub thumbnail: Option<String>,
    pub thumbnails: Option<Vec<Thumbnail>>,
}
#[derive(Deserialize)]
pub struct Thumbnail {
    #[serde(default)]
    pub url: Option<String>,
}

/// An upload, as it goes to the phone and the stage.
#[derive(Clone, Serialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub duration_ms: i128,
    pub thumbnail: String,
    /// A song may be called otherwise, its video never is.
    pub video: Video,
}
#[derive(Clone, Serialize)]
pub struct Video {
    pub title: String,
    pub channel: String,
}

fn first<'a>(options: impl IntoIterator<Item = &'a Option<String>>) -> &'a str {
    options.into_iter().flatten().find(|s| !s.is_empty()).map_or("", String::as_str)
}

pub fn clean_artist(name: &str) -> Result<String> {
    let cleaned = pattern!(r"\s*-\s*topic\s*$", Flags::IGNORECASE).sub("", text::strip(name))?;
    let cleaned = text::strip(&cleaned);
    Ok(if cleaned.is_empty() { "Unknown" } else { cleaned }.to_owned())
}

/// How likely this upload has the song as it is on the record.
pub fn rank(title: &str, duration: Option<f64>, uploader: &str) -> Result<f64> {
    let title = text::lower(title);
    let has = |words: &str| title.contains(words);
    let mut score = 0.0;
    if has("official audio") {
        score += 5.0;
    } else if has("audio") {
        score += 3.0;
    }
    let video = pattern!(r"\bmv\b", Flags::EMPTY).search(&title)?.is_some();
    let live = pattern!(r"\blive\b", Flags::EMPTY).search(&title)?.is_some();
    // not as on the record
    let otherwise = pattern!(
        r"\bcover(?:ed)?\b|커버|sung by|line distribution|karaoke|노래방|nightcore|sped[ -]up|\bslowed\b|\b8d\b",
        Flags::IGNORECASE
    );
    for (holds, worth) in [
        (has("가사"), 4.0),
        (has("lyric"), 4.0),
        (has("music video"), -4.0),
        (has("m/v"), -4.0),
        (video, -3.0),
        (live, -2.0),
        (has("reaction"), -4.0),
        (otherwise.search(&title)?.is_some(), -6.0),
        (has("official") && !has("official audio"), 1.0),
        (text::rstrip(&text::lower(uploader)).ends_with("- topic"), 1.0),
    ] {
        if holds {
            score += worth;
        }
    }
    if let Some(seconds) = duration.filter(|seconds| *seconds > 0.0) {
        score += if (90.0..=480.0).contains(&seconds) { 2.0 } else { -2.0 };
    }
    Ok(score)
}

/// Whether this upload most likely has the song as it is on the record: one with its lyrics, or the official audio.
pub fn sung(title: &str, artist: &str, duration_ms: f64) -> Result<bool> {
    Ok(pattern!(r"remix|리믹스", Flags::IGNORECASE).search(title)?.is_none() && rank(title, Some(duration_ms / 1000.0), artist)? >= 6.0)
}

impl Entry {
    pub fn rank(&self) -> Result<f64> {
        rank(self.title.as_deref().unwrap_or_default(), self.duration, first([&self.uploader, &self.channel]))
    }

    pub fn picture(&self, video_id: &str) -> String {
        let web = |url: &&str| url.starts_with("http");
        self.thumbnail
            .as_deref()
            .filter(web)
            .or_else(|| self.thumbnails.iter().flatten().rev().filter_map(|t| t.url.as_deref()).find(web))
            .map_or_else(|| format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"), str::to_owned)
    }

    /// `None` for what has no name or no address.
    pub fn track(&self) -> Result<Option<Track>, Wrong> {
        let id = text::strip(self.id.as_deref().unwrap_or_default());
        let title = text::strip(self.title.as_deref().unwrap_or_default());
        if id.is_empty() || title.is_empty() {
            return Ok(None);
        }
        let artist = clean_artist(first([&self.uploader, &self.channel, &self.artist]))?;
        Ok(Some(Track {
            id: id.to_owned(),
            title: title.to_owned(),
            duration_ms: match self.duration.filter(|seconds| *seconds > 0.0) {
                Some(seconds) => num::round(seconds * 1000.0)?,
                None => 0,
            },
            thumbnail: self.picture(id),
            video: Video { title: title.to_owned(), channel: artist.clone() },
            artist,
        }))
    }

    /// Not a compilation, a loop or a long mix: she offers songs, not hour-long videos.
    pub fn is_single_song(&self) -> Result<bool> {
        let compilation = pattern!(
            r"playlist|플레이리스트|플리|\bmix\b|mixtape|compilation|nonstop|non-stop|모음|연속\s*듣기|\d+\s*(?:시간|hours?|hrs?)\b|\d+\s*곡|top\s*\d+|best\s*\d+",
            Flags::IGNORECASE
        );
        Ok(self.duration.is_none_or(|seconds| seconds <= MAX_SONG_SECONDS)
            && compilation.search(self.title.as_deref().unwrap_or_default())?.is_none())
    }
}

#[derive(Debug)]
pub enum Wrong {
    Pattern(ReError),
    Number(NumError),
}
impl From<ReError> for Wrong {
    fn from(e: ReError) -> Self {
        Self::Pattern(e)
    }
}
impl From<NumError> for Wrong {
    fn from(e: NumError) -> Self {
        Self::Number(e)
    }
}

// ---------------------------------------------------------------- what he is in the mood for

fn table(rows: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    rows.lines().filter_map(|row| row.split_once('\t'))
}

/// The place of a word in an English query: the season or the occasion, how it feels, what it is.
fn order(word: &str) -> Option<u8> {
    table(include_str!("order.tsv")).find(|(known, _)| *known == word).and_then(|(_, order)| order.parse().ok())
}

fn is_hangul(c: char) -> bool {
    ('가'..='힣').contains(&c)
}

pub fn english_mood(mood: &str) -> Option<String> {
    let known = |word: &str| table(include_str!("moods.tsv")).find(|(mood, _)| *mood == word).map(|(_, english)| english);
    let mood = mood.replace("비 오는", "비오는");
    let mut words: Vec<(u8, &str)> = Vec::new();
    for word in text::split(&mood) {
        let word = text::strip_of(word, ".,!?~");
        if word.is_empty() {
            continue;
        }
        if word.chars().any(is_hangul) {
            let stem = word.strip_suffix(['한', '은', '는', '의', '에', '를', '이', '가', '도', '와', '과', '로']).unwrap_or(word);
            if let Some(english) = known(word).or_else(|| known(stem)).filter(|english| !english.is_empty()) {
                words.push((order(english).unwrap_or(1), english));
            }
        } else {
            words.push((order(&text::lower(word)).unwrap_or(1), word));
        }
    }
    if words.is_empty() {
        return None;
    }
    words.sort_by_key(|(order, _)| *order);
    let mut words: Vec<&str> = words.into_iter().map(|(_, word)| word).collect();
    if !words.iter().any(|word| order(word) == Some(2)) {
        words.push("songs");
    }
    Some(words.join(" "))
}

/// What YouTube is asked for a playlist.
pub fn queries(mood: &str) -> Vec<String> {
    let mood = text::strip(mood);
    if mood.is_empty() {
        return Vec::new();
    }
    if !mood.chars().any(is_hangul) {
        return vec![format!("{mood} songs"), format!("{mood} official audio")];
    }
    let first = if mood.contains("노래") { mood.to_owned() } else { format!("{mood} 노래") };
    vec![first, format!("{} official audio", english_mood(mood).as_deref().unwrap_or(mood))]
}

pub fn normalize_title(title: &str) -> Result<String> {
    let mut title = text::lower(title);
    for (what, instead) in [
        (pattern!(r"\([^)]*\)|\[[^\]]*\]", Flags::EMPTY), " "),
        (pattern!(r"\b(?:feat|ft)\.?\s+.*$", Flags::EMPTY), " "),
        (pattern!(r"[^0-9a-z가-힣]+", Flags::EMPTY), " "),
    ] {
        title = what.sub(instead, &title)?;
    }
    Ok(text::split(&title).join(" "))
}

// ---------------------------------------------------------------- which of them is the song

/// Which of these search results is this song by this artist. `by_anyone`: rather another's than none. `certain`: only one that names him.
pub fn fitting<'a>(
    videos: impl IntoIterator<Item = (&'a str, &'a str)>,
    title: &str,
    artist: &str,
    by_anyone: bool,
    certain: bool,
) -> Result<Option<usize>> {
    // it names many songs and singers, and is none of them
    let several = pattern!(r"mash[ -]?up|매시업|medley|메들리", Flags::IGNORECASE);
    let all = several.search(title)?.is_some();
    let mut best: Option<(u8, usize)> = None;
    for (at, (name, by)) in videos.into_iter().enumerate() {
        if !all && several.search(name)?.is_some() {
            continue;
        }
        if let Some(sure) = fits(name, by, title, artist)?
            && (sure > 0 || by_anyone)
            && (sure == 2 || !certain)
            && best.is_none_or(|(most, _)| sure > most)
        {
            best = Some((sure, at));
        }
    }
    Ok(best.map(|(_, at)| at))
}

/// Hangul consonants as a romanisation has them, whatever its system.
pub(super) const FIRST: [&str; 19] = ["k", "k", "n", "t", "t", "r", "m", "p", "p", "s", "s", "", "j", "j", "j", "k", "t", "p", "h"];
pub(super) const LAST: [&str; 28] = [
    "", "k", "k", "k", "n", "n", "n", "t", "r", "r", "r", "r", "r", "r", "r", "r", "m", "p", "p", "s", "s", "n", "j", "j", "k", "t", "p",
    "",
];

/// The first and the last consonant of a Hangul syllable.
pub(super) fn consonants(c: char) -> Option<(&'static str, &'static str)> {
    let k = usize::try_from(u32::from(c).checked_sub(0xAC00).filter(|k| *k < 11172)?).ok()?;
    Some((FIRST.get(k.div_euclid(588))?, LAST.get(k.checked_rem(28)?)?))
}

/// Letters that are written for the same sound become one, and what is doubled is written once.
pub(super) fn alike(letters: &str, from: &str, to: &str) -> Vec<char> {
    let mut out: Vec<char> = letters.chars().map(|c| from.chars().zip(to.chars()).find(|(a, _)| *a == c).map_or(c, |(_, b)| b)).collect();
    out.dedup();
    out
}

/// The consonants of a name, so that 심플리시티 and Simplicity are nearly the same.
pub fn sound(name: &str) -> Result<Vec<char>> {
    let mut out = String::new();
    for c in pattern!(r"c(?=[eiy])", Flags::EMPTY).sub("s", &text::lower(name))?.chars() {
        match consonants(c) {
            Some((first, last)) => out.extend([first, last]),
            None => out.push(c),
        }
    }
    let mut out = out.replace("ng", "n").replace("ch", "j");
    out.retain(|c| (c.is_ascii_lowercase() || c.is_ascii_digit()) && !matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'w' | 'y' | 'h'));
    Ok(alike(&out, "gdblzcqfvx", "ktprskkppk"))
}

/// How surely an album the shop calls `name` is the one he calls `title`: 0 to 1.
pub fn named_alike(title: &str, name: &str) -> Result<f64> {
    let edition = pattern!(r"\s+-\s+(?:EP|Single|the\b.*\balbum)$", Flags::IGNORECASE);
    let (wanted, bare) = (called(title)?, edition.sub("", name)?);
    if !wanted.is_disjoint(&called(&bare)?) {
        return Ok(1.0);
    }
    if run_of(&tokens(&bare)?, &wanted).is_some() {
        return Ok(0.9);
    }
    let (ours, theirs) = (sound(title)?, sound(&bare)?);
    let alike = if ours.len().min(theirs.len()) > 2 { diff::Matcher::new(&ours, &theirs, false).ratio() } else { 0.0 };
    Ok(if alike >= 0.8 { alike * 0.85 } else { 0.0 })
}

// ---------------------------------------------------------------- his sign-in

/// A cookie of a browser, as its developer tools tell it.
#[derive(Deserialize)]
pub struct Cookie {
    pub domain: String,
    pub path: String,
    pub secure: bool,
    /// Seconds since 1970; one that goes with the browser has none, or a negative one.
    pub expires: f64,
    pub name: String,
    pub value: String,
}

/// The file that yt-dlp reads. A cookie that goes with the browser ends at 0.
pub fn netscape(cookies: &[Cookie]) -> String {
    let flag = |on| if on { "TRUE" } else { "FALSE" };
    let mut rows: Vec<String> = cookies
        .iter()
        .map(|c| {
            let (all, secure) = (flag(c.domain.starts_with('.')), flag(c.secure));
            format!("{}\t{all}\t{}\t{secure}\t{:.0}\t{}\t{}\n", c.domain, c.path, c.expires.trunc().max(0.0), c.name, c.value)
        })
        .collect();
    rows.sort_unstable();
    format!("# Netscape HTTP Cookie File\n{}", rows.concat())
}
